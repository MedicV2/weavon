//! The ONNX Runtime backend.
//!
//! The pack holds a runner program, built against ONNX Runtime (MIT), and
//! the PP-OCRv5 models. This program never loads ONNX Runtime into its own
//! process. It starts the runner once for each model call, as
//! `RUNNER MODEL.onnx`, writes one input tensor to the standard input of the
//! runner, and reads one output tensor from its standard output.
//!
//! A tensor frame is the bytes `WOTR`, the version byte 1, the dimension
//! count `n`, `n` dimensions as little-endian `u32`, and the values as
//! little-endian `f32`, row-major. The runner exits with 0 after it writes
//! the output, and with another code and a message on standard error when
//! it fails.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::backend::OcrBackend;
use crate::ctc::{ClassProbs, Dictionary};
use crate::detect::ProbMap;
use crate::error::{Failure, Result};
use crate::preprocess::PreparedPage;
use crate::tensor::{LINE_HEIGHT, LineTensor};

/// The first bytes of a tensor frame.
pub const MAGIC: &[u8; 4] = b"WOTR";

/// The version of the tensor frame.
pub const VERSION: u8 = 1;

/// The largest number of values in one tensor.
pub const MAX_VALUES: usize = 1 << 26;

/// The longest side of the page tensor of the detection model.
pub const DETECTION_SIDE: usize = 960;

/// The unclip ratio of the DB detection model.
pub const UNCLIP_RATIO: f64 = 1.5;

const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const DEVIATION: [f32; 3] = [0.229, 0.224, 0.225];

/// A float tensor.
#[derive(Debug, Clone, PartialEq)]
pub struct Tensor {
    dims: Vec<usize>,
    data: Vec<f32>,
}

impl Tensor {
    /// Returns the tensor, or `None` when the count of values does not match
    /// the dimensions or passes [`MAX_VALUES`].
    pub fn new(dims: Vec<usize>, data: Vec<f32>) -> Option<Tensor> {
        let count = dims.iter().try_fold(1usize, |n, &d| n.checked_mul(d))?;
        (count == data.len() && count <= MAX_VALUES).then_some(Tensor { dims, data })
    }

    /// Returns the dimensions.
    pub fn dims(&self) -> &[usize] {
        &self.dims
    }

    /// Returns the values.
    pub fn data(&self) -> &[f32] {
        &self.data
    }

    /// Returns the frame of the tensor.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(6 + 4 * self.dims.len() + 4 * self.data.len());
        out.extend_from_slice(MAGIC);
        out.push(VERSION);
        out.push(self.dims.len() as u8);
        for &dim in &self.dims {
            out.extend_from_slice(&(dim as u32).to_le_bytes());
        }
        for &value in &self.data {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out
    }

    /// Reads a frame.
    ///
    /// # Errors
    ///
    /// A message for a frame with a wrong header or a wrong length.
    pub fn decode(bytes: &[u8]) -> std::result::Result<Tensor, String> {
        let header = bytes
            .get(..6)
            .filter(|head| &head[..4] == MAGIC && head[4] == VERSION)
            .ok_or("The output does not start with a version 1 tensor frame.")?;
        let rank = usize::from(header[5]);
        let dims: Vec<usize> = bytes
            .get(6..6 + 4 * rank)
            .ok_or("The output ends in its dimensions.")?
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&b| u32::from_le_bytes(b) as usize)
            .collect();
        let values = &bytes[6 + 4 * rank..];
        let (floats, rest) = values.as_chunks::<4>();
        if !rest.is_empty() || floats.len() > MAX_VALUES {
            return Err(format!(
                "The output has {} bytes of values, not a count of at most {MAX_VALUES} floats.",
                values.len()
            ));
        }
        let data = floats.iter().map(|&b| f32::from_le_bytes(b)).collect();
        Tensor::new(dims, data)
            .ok_or_else(|| "The output values do not fill its dimensions.".to_owned())
    }
}

/// The backend that runs the PP-OCRv5 models through the runner of a pack.
pub struct OnnxBackend {
    runner: PathBuf,
    detector: PathBuf,
    recognizer: PathBuf,
    dictionary: Dictionary,
}

impl OnnxBackend {
    /// Returns a backend with the runner, the two models and the dictionary
    /// of the recognition model.
    pub fn new(
        runner: PathBuf,
        detector: PathBuf,
        recognizer: PathBuf,
        dictionary: Dictionary,
    ) -> OnnxBackend {
        OnnxBackend {
            runner,
            detector,
            recognizer,
            dictionary,
        }
    }

    fn run(&self, model: &Path, input: &Tensor) -> Result<Tensor> {
        let failed = |what: String| Failure::Backend(format!("The ONNX runner failed. {what}"));
        let mut child = Command::new(&self.runner)
            .arg(model)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| failed(format!("It did not start. {error}")))?;
        let frame = input.encode();
        let (Some(mut stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(failed("Its pipes did not open.".to_owned()));
        };
        let limit = (6 + 4 * 255 + 4 * MAX_VALUES) as u64;
        let (output, message) = std::thread::scope(|scope| {
            scope.spawn(move || {
                let _ = stdin.write_all(&frame);
            });
            let errors = scope.spawn(move || {
                let mut message = Vec::new();
                let _ = stderr.take(64 << 10).read_to_end(&mut message);
                message
            });
            let mut output = Vec::new();
            let read = stdout.take(limit + 1).read_to_end(&mut output);
            (read.map(|_| output), errors.join().unwrap_or_default())
        });
        let status = child
            .wait()
            .map_err(|error| failed(format!("It did not stop. {error}")))?;
        let message = String::from_utf8_lossy(&message).trim().to_owned();
        if !status.success() {
            return Err(failed(format!("It exited with {status}. {message}")));
        }
        let output = output.map_err(|error| failed(format!("Its output did not read. {error}")))?;
        if output.len() as u64 > limit {
            return Err(failed("Its output is too large.".to_owned()));
        }
        Tensor::decode(&output).map_err(failed)
    }
}

fn multiple_of_32(side: f64) -> usize {
    ((side / 32.0).round() as usize).max(1) * 32
}

impl OcrBackend for OnnxBackend {
    fn detect(&mut self, page: &PreparedPage) -> Result<ProbMap> {
        let (width, height) = (page.gray.width(), page.gray.height());
        let longest = width.max(height).max(1) as f64;
        let factor = (DETECTION_SIDE as f64 / longest).min(1.0);
        let (tw, th) = (
            multiple_of_32(width as f64 * factor),
            multiple_of_32(height as f64 * factor),
        );
        let scaled = page.gray.resized(tw, th);
        let mut data = Vec::with_capacity(3 * tw * th);
        for channel in 0..3 {
            data.extend(
                scaled
                    .pixels()
                    .iter()
                    .map(|&v| (f32::from(v) / 255.0 - MEAN[channel]) / DEVIATION[channel]),
            );
        }
        let input = Tensor::new(vec![1, 3, th, tw], data).ok_or_else(|| {
            Failure::Limit("The page is too large for the detection model.".to_owned())
        })?;
        let output = self.run(&self.detector, &input)?;
        let &[1, 1, map_height, map_width] = output.dims() else {
            return Err(Failure::Backend(format!(
                "The detection model gave a tensor of shape {:?}, not [1, 1, H, W].",
                output.dims()
            )));
        };
        Ok(ProbMap {
            width: map_width,
            height: map_height,
            scale_x: width as f64 / map_width.max(1) as f64,
            scale_y: height as f64 / map_height.max(1) as f64,
            unclip_ratio: UNCLIP_RATIO,
            data: output.data,
        })
    }

    fn recognize(&mut self, lines: &[LineTensor]) -> Result<Vec<ClassProbs>> {
        if lines.is_empty() {
            return Ok(Vec::new());
        }
        let widest = lines.iter().map(LineTensor::width).max().unwrap_or(1);
        let mut data = Vec::with_capacity(lines.len() * 3 * LINE_HEIGHT * widest);
        for line in lines {
            for row in line.data().chunks_exact(line.width()) {
                data.extend_from_slice(row);
                data.resize(data.len() + widest - line.width(), 1.0);
            }
        }
        let input = Tensor::new(vec![lines.len(), 3, LINE_HEIGHT, widest], data)
            .ok_or_else(|| Failure::Limit("The lines are too large for one batch.".to_owned()))?;
        let output = self.run(&self.recognizer, &input)?;
        let classes = self.dictionary.class_count();
        let &[count, steps, width] = output.dims() else {
            return Err(Failure::Backend(format!(
                "The recognition model gave a tensor of shape {:?}, not [N, T, C].",
                output.dims()
            )));
        };
        if count != lines.len() || width != classes {
            return Err(Failure::Backend(format!(
                "The recognition model gave {count} lines of {width} classes, not {} lines of {classes}.",
                lines.len()
            )));
        }
        Ok(output
            .data
            .chunks_exact((steps * classes).max(1))
            .filter_map(|chunk| ClassProbs::new(steps, classes, chunk.to_vec()))
            .collect())
    }

    fn dictionary(&self) -> &Dictionary {
        &self.dictionary
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_VALUES, Tensor};

    #[test]
    fn a_tensor_frame_round_trips_and_a_bad_frame_is_refused() {
        let tensor = Tensor::new(vec![1, 2, 3], vec![0.0, 1.0, -1.5, 2.0, 3.0, 0.25]).unwrap();
        let frame = tensor.encode();
        assert_eq!(&frame[..6], b"WOTR\x01\x03");
        assert_eq!(Tensor::decode(&frame).unwrap(), tensor);
        assert!(Tensor::decode(&frame[..frame.len() - 1]).is_err());
        assert!(Tensor::decode(&frame[..frame.len() - 4]).is_err());
        assert!(Tensor::decode(b"WOTR\x02\x00").is_err());
        let mut huge = b"WOTR\x01\x02".to_vec();
        huge.extend_from_slice(&u32::MAX.to_le_bytes());
        huge.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(Tensor::decode(&huge).is_err());
        assert!(Tensor::new(vec![MAX_VALUES + 1], vec![0.0; 1]).is_none());
    }
}

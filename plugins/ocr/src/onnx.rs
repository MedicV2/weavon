//! The ONNX Runtime backend.
//!
//! The pack holds a runner program, built against ONNX Runtime (MIT), and
//! the PP-OCRv5 models. This program never loads ONNX Runtime into its own
//! process. A session shares a runner across the two models and all pages.
//! Other runners read one input tensor and write one output tensor per call.
//!
//! A tensor frame is the bytes `WOTR`, the version byte 1, the dimension
//! count `n`, `n` dimensions as little-endian `u32`, and the values as
//! little-endian `f32`, row-major.

use std::io::{self, Read, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::str::FromStr;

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

/// The device requested from the ONNX runner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Device {
    /// Use the CPU.
    Cpu,
    /// Use the WebGPU execution provider on Metal.
    Metal,
    /// Use the Core ML execution provider.
    CoreMl,
}

impl Device {
    /// Returns the name for the command line and the runner environment.
    pub fn name(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Metal => "metal",
            Self::CoreMl => "coreml",
        }
    }
}

impl FromStr for Device {
    type Err = String;

    fn from_str(name: &str) -> std::result::Result<Self, String> {
        [Self::Cpu, Self::Metal, Self::CoreMl]
            .into_iter()
            .find(|device| device.name() == name)
            .ok_or_else(|| format!("Unknown OCR device {name:?}."))
    }
}

#[derive(Clone, Copy)]
enum Model {
    Detection = 0,
    Recognition = 1,
}

struct Session(Child);

impl Session {
    fn request(&mut self, model: Model, frame: &[u8]) -> io::Result<Tensor> {
        let child = &mut self.0;
        let stdin = child.stdin.as_mut().ok_or(io::ErrorKind::BrokenPipe)?;
        stdin.write_all(&[model as u8])?;
        stdin.write_all(frame)?;
        let stdout = child.stdout.as_mut().ok_or(io::ErrorKind::BrokenPipe)?;
        let mut header = [0; 6];
        stdout.read_exact(&mut header)?;
        if &header[..4] != MAGIC || header[4] != VERSION || !matches!(header[5], 3 | 4) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut dims = Vec::new();
        let mut count = 1usize;
        for _ in 0..header[5] {
            let mut bytes = [0; 4];
            stdout.read_exact(&mut bytes)?;
            let size = u32::from_le_bytes(bytes) as usize;
            count = count
                .checked_mul(size)
                .filter(|n| (1..=MAX_VALUES).contains(n))
                .ok_or(io::ErrorKind::InvalidData)?;
            dims.push(size);
        }
        let mut values = Vec::with_capacity(count.min(1 << 20));
        let mut buf = [0; 16384];
        while values.len() < count {
            let n = (count - values.len()).min(buf.len() / 4);
            stdout.read_exact(&mut buf[..4 * n])?;
            values.extend(
                buf[..4 * n]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|&b| f32::from_le_bytes(b)),
            );
        }
        Ok(Tensor { dims, data: values })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let child = &mut self.0;
        drop(child.stdin.take());
        drop(child.stdout.take());
        for _ in 0..100 {
            if let Ok(Some(_)) = child.try_wait() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// The backend that runs the PP-OCRv5 models through the runner of a pack.
pub struct OnnxBackend {
    pub(crate) device: Device,
    session: Option<Session>,
    pub(crate) width_buckets: bool,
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
            device: Device::Cpu,
            session: None,
            width_buckets: false,
            runner,
            detector,
            recognizer,
            dictionary,
        }
    }

    /// Returns the active device. A failed accelerator switches to the CPU.
    pub fn device(&self) -> Device {
        self.device
    }

    pub(crate) fn start_session(&mut self) -> Result<()> {
        let child = Command::new(&self.runner)
            .arg("--session")
            .arg(&self.detector)
            .arg(&self.recognizer)
            .env("WEAVON_OCR_DEVICE", self.device.name())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| Failure::Backend(format!("The ONNX runner did not start. {e}")))?;
        self.session = Some(Session(child));
        Ok(())
    }

    fn run(&mut self, model: Model, input: &Tensor) -> Result<Tensor> {
        let frame = input.encode();
        let attempt = |backend: &mut Self| {
            let path = match model {
                Model::Detection => &backend.detector,
                Model::Recognition => &backend.recognizer,
            };
            let output = match &mut backend.session {
                Some(session) => session.request(model, &frame).map_err(|error| {
                    Failure::Backend(format!("The ONNX session failed. {error}"))
                })?,
                None => backend.invoke(path, &frame)?,
            };
            let valid = match (model, output.dims()) {
                (Model::Detection, [1, 1, _, _]) => true,
                (Model::Recognition, [count, _, classes]) => {
                    *count == input.dims[0] && *classes == backend.dictionary.class_count()
                }
                _ => false,
            };
            if !valid || output.dims.contains(&0) {
                return Err(Failure::Backend(format!(
                    "The model {} gave an invalid output shape {:?}.",
                    path.display(),
                    output.dims
                )));
            }
            if output.data.iter().any(|p| !(0.0..=1.0).contains(p)) {
                return Err(Failure::Backend(
                    "The ONNX model gave an invalid probability.".to_owned(),
                ));
            }
            Ok(output)
        };
        match attempt(self) {
            Err(error) if self.device != Device::Cpu => {
                eprintln!(
                    "weavon-ocr: {} failed. {error} Retrying on the CPU.",
                    self.device.name()
                );
                self.device = Device::Cpu;
                if self.session.take().is_some() {
                    self.start_session()?;
                }
                attempt(self)
            }
            result => result,
        }
    }

    fn invoke(&self, model: &Path, frame: &[u8]) -> Result<Tensor> {
        let failed = |what: String| Failure::Backend(format!("The ONNX runner failed. {what}"));
        let mut child = Command::new(&self.runner)
            .arg(model)
            .env("WEAVON_OCR_DEVICE", self.device.name())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| failed(format!("It did not start. {error}")))?;
        let (Some(mut stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(failed("Its pipes did not open.".to_owned()));
        };
        let limit = (6 + 4 * 255 + 4 * MAX_VALUES) as u64;
        let (write, output, message) = std::thread::scope(|scope| {
            let writer = scope.spawn(move || stdin.write_all(frame));
            let errors = scope.spawn(move || {
                let mut message = Vec::new();
                let _ = stderr.take(64 << 10).read_to_end(&mut message);
                message
            });
            let mut output = Vec::new();
            let read = stdout.take(limit + 1).read_to_end(&mut output);
            (
                writer.join(),
                read.map(|_| output),
                errors.join().unwrap_or_default(),
            )
        });
        let status = child
            .wait()
            .map_err(|error| failed(format!("It did not stop. {error}")))?;
        let message = String::from_utf8_lossy(&message).trim().to_owned();
        if !status.success() {
            return Err(failed(format!("It exited with {status}. {message}")));
        }
        if !matches!(write, Ok(Ok(()))) {
            return Err(failed("The input did not write.".to_owned()));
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
        let output = self.run(Model::Detection, &input)?;
        let (map_height, map_width) = (output.dims[2], output.dims[3]);
        Ok(ProbMap {
            width: map_width,
            height: map_height,
            scale_x: width as f64 / map_width as f64,
            scale_y: height as f64 / map_height as f64,
            unclip_ratio: UNCLIP_RATIO,
            data: output.data,
        })
    }

    fn recognize(&mut self, lines: &[LineTensor]) -> Result<Vec<ClassProbs>> {
        if lines.is_empty() {
            return Ok(Vec::new());
        }
        let widest = lines.iter().map(LineTensor::width).max().unwrap_or(1);
        let mut order: Vec<usize> = (0..lines.len()).collect();
        let bucket = |&i: &usize| lines[i].width().div_ceil(widest.div_ceil(4));
        if self.width_buckets {
            order.sort_by_key(bucket);
        }
        let mut results = vec![None; lines.len()];
        let classes = self.dictionary.class_count();
        let mut remaining = MAX_VALUES;
        let grouped = self.width_buckets;
        for group in order.chunk_by(|a, b| !grouped || bucket(a) == bucket(b)) {
            let width = group.iter().map(|&i| lines[i].width()).max().unwrap_or(1);
            let stride = 3 * LINE_HEIGHT * width;
            if group.len() > remaining / stride {
                return Err(Failure::Limit(
                    "The lines are too large for one page.".to_owned(),
                ));
            }
            remaining -= group.len() * stride;
            let mut data = Vec::with_capacity(group.len() * stride);
            for &i in group {
                let line = &lines[i];
                for row in line.data().chunks_exact(line.width()) {
                    data.extend_from_slice(row);
                    data.resize(data.len() + width - line.width(), 1.0);
                }
            }
            let input = Tensor {
                dims: vec![group.len(), 3, LINE_HEIGHT, width],
                data,
            };
            let output = self.run(Model::Recognition, &input)?;
            let steps = output.dims[1];
            for (&i, row) in group.iter().zip(output.data.chunks_exact(steps * classes)) {
                results[i] = ClassProbs::new(steps, classes, row.to_vec());
            }
        }
        results
            .into_iter()
            .collect::<Option<_>>()
            .ok_or_else(|| Failure::Backend("Missing recognition output.".to_owned()))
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

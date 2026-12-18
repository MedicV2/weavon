//! The command line of `weavon-ocr`.

use std::ffi::OsString;
use std::io::{Read as _, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;

use weavon_ocr::backend::{OcrBackend, ReferenceBackend};
use weavon_ocr::ctc::Dictionary;
use weavon_ocr::error::{Failure, Result};
use weavon_ocr::onnx::Device;
use weavon_ocr::pack::{self, CheckedPack};
use weavon_ocr::{read_batch, read_page, selftest};

const USAGE: &str = "\
Usage:
  weavon-ocr --pack DIR [--lang TAG] [--device auto|cpu|metal|coreml] [--batch] < PAGE
  weavon-ocr --runtime reference --dict FILE [--batch] < PAGE
  weavon-ocr pack-check DIR
  weavon-ocr pack-check FILE.wvpk --root-key HEX --index FILE --index-sig FILE
  weavon-ocr self-test

PAGE is a one-page PDF file, a PNG image, a JPEG image or a binary PNM image.
The program writes the page as Pandoc JSON. WEAVON_OCR_PAGE picks the page of
a PDF file with more than one page. --device overrides WEAVON_OCR_DEVICE.
With --batch, give a scanned PDF or pages with little-endian u32 byte counts.
The program writes one JSON document per line.
The default is auto. An unavailable accelerator selects the CPU.

Exit codes: 0 success, 2 usage, 3 input, 4 limit, 5 pack, 6 backend.";

const MAX_INPUT_BYTES: u64 = 256 << 20;

enum Command {
    Read {
        runtime: Runtime,
        batch: bool,
    },
    PackCheck {
        path: PathBuf,
        signed: Option<[String; 3]>,
    },
    SelfTest,
    Help,
    Version,
}

enum Runtime {
    Onnx {
        pack: PathBuf,
        language: Option<String>,
        device: Option<Device>,
    },
    Reference(PathBuf),
}

fn parse(args: Vec<OsString>) -> Result<Command> {
    let usage = |message: String| Failure::Usage(format!("{message}\n\n{USAGE}"));
    let mut args = args.into_iter().map(|arg| {
        arg.into_string()
            .map_err(|arg| usage(format!("The argument {arg:?} is not UTF-8.")))
    });
    let mut options: Vec<(String, String)> = Vec::new();
    let mut words = Vec::new();
    let mut batch = false;
    while let Some(arg) = args.next() {
        let arg = arg?;
        match arg.as_str() {
            "--batch" if !batch => {
                batch = true;
                continue;
            }
            "-h" | "--help" => return Ok(Command::Help),
            "-V" | "--version" => return Ok(Command::Version),
            _ => {}
        }
        let Some(option) = arg.strip_prefix("--") else {
            words.push(arg);
            continue;
        };
        let (name, value) = match option.split_once('=') {
            Some((name, value)) => (name.to_owned(), value.to_owned()),
            None => {
                let value = args
                    .next()
                    .transpose()?
                    .ok_or_else(|| usage(format!("--{option} needs a value.")))?;
                (option.to_owned(), value)
            }
        };
        if ![
            "runtime",
            "pack",
            "dict",
            "lang",
            "device",
            "root-key",
            "index",
            "index-sig",
        ]
        .contains(&name.as_str())
        {
            return Err(usage(format!("The option --{name} is unknown.")));
        }
        if options.iter().any(|(known, _)| *known == name) {
            return Err(usage(format!("The option --{name} occurs two times.")));
        }
        options.push((name, value));
    }
    let mut take = |name: &str| {
        options
            .iter()
            .position(|(known, _)| known == name)
            .map(|index| options.remove(index).1)
    };
    if batch && !words.is_empty() {
        return Err(usage("Use --batch when you read pages.".to_owned()));
    }
    let command = match words.as_slice() {
        [] => Command::Read {
            batch,
            runtime: match (take("runtime").as_deref(), take("pack"), take("dict")) {
                (None | Some("onnx"), Some(pack), None) => Runtime::Onnx {
                    pack: pack.into(),
                    language: take("lang"),
                    device: device_option(take("device"))?,
                },
                (Some("reference"), None, Some(dict)) => Runtime::Reference(dict.into()),
                _ => {
                    return Err(usage(
                        "Give --pack DIR, or --runtime reference with --dict FILE.".to_owned(),
                    ));
                }
            },
        },
        [word, path] if word == "pack-check" => {
            let signed = match (take("root-key"), take("index"), take("index-sig")) {
                (Some(key), Some(index), Some(signature)) => Some([key, index, signature]),
                (None, None, None) => None,
                _ => {
                    return Err(usage(
                        "A pack file needs --root-key, --index and --index-sig.".to_owned(),
                    ));
                }
            };
            Command::PackCheck {
                path: path.into(),
                signed,
            }
        }
        [word] if word == "self-test" => Command::SelfTest,
        _ => return Err(usage(format!("The arguments {words:?} are not a command."))),
    };
    match options.first() {
        Some((name, _)) => Err(usage(format!("The option --{name} does not apply here."))),
        None => Ok(command),
    }
}

fn device_option(option: Option<String>) -> Result<Option<Device>> {
    let value = match option {
        Some(value) => value,
        None => match std::env::var("WEAVON_OCR_DEVICE") {
            Ok(value) => value,
            Err(std::env::VarError::NotPresent) => return Ok(None),
            Err(_) => return Err(Failure::Usage("WEAVON_OCR_DEVICE is not UTF-8.".to_owned())),
        },
    };
    match value.as_str() {
        "auto" => Ok(None),
        name => name.parse().map(Some).map_err(Failure::Usage),
    }
}

fn page_number() -> Result<usize> {
    match std::env::var("WEAVON_OCR_PAGE") {
        Err(_) => Ok(1),
        Ok(text) => text
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|&page| page > 0)
            .ok_or_else(|| {
                Failure::Usage(format!("WEAVON_OCR_PAGE is {text:?}, not a page number."))
            }),
    }
}

fn read_input() -> Result<Vec<u8>> {
    let mut input = Vec::new();
    std::io::stdin()
        .take(MAX_INPUT_BYTES + 1)
        .read_to_end(&mut input)
        .map_err(|error| Failure::Input(format!("Standard input did not read. {error}")))?;
    if input.len() as u64 > MAX_INPUT_BYTES {
        return Err(Failure::Limit(format!(
            "The input is larger than {MAX_INPUT_BYTES} bytes."
        )));
    }
    Ok(input)
}

fn summary(pack: &CheckedPack) -> String {
    let languages: Vec<&str> = pack
        .config
        .recognizers
        .iter()
        .flat_map(|r| r.languages.iter().map(String::as_str))
        .collect();
    format!(
        "pack-check: {} {} for {}: {} files checked, languages {}.",
        pack.name,
        pack.version,
        pack.target,
        pack.files.len(),
        languages.join(" ")
    )
}

fn run() -> Result<()> {
    let mut stdout = std::io::stdout().lock();
    let mut print = |text: &str| {
        writeln!(stdout, "{text}")
            .map_err(|error| Failure::Usage(format!("Standard output did not write. {error}")))
    };
    match parse(std::env::args_os().skip(1).collect())? {
        Command::Help => print(USAGE),
        Command::Version => print(concat!("weavon-ocr ", env!("CARGO_PKG_VERSION"))),
        Command::SelfTest => print(&selftest::run()?),
        Command::PackCheck { path, signed } => {
            let checked = match signed {
                Some([key, index, signature]) => {
                    pack::check_wvpk(&path, &key, index.as_ref(), signature.as_ref())?
                }
                None => pack::check_dir(&path)?,
            };
            print(&summary(&checked))
        }
        Command::Read { runtime, batch } => {
            let page = if batch { 1 } else { page_number()? };
            let mut backend: Box<dyn OcrBackend> = match runtime {
                Runtime::Onnx {
                    pack,
                    language,
                    device,
                } => {
                    let backend =
                        pack::check_dir(&pack)?.backend_on(language.as_deref(), device)?;
                    if let Some(requested) = device
                        && requested != backend.device()
                    {
                        eprintln!(
                            "weavon-ocr: {} is unavailable. Using the CPU.",
                            requested.name()
                        );
                    }
                    Box::new(backend)
                }
                Runtime::Reference(path) => {
                    let bytes = std::fs::read(&path)
                        .map_err(|error| Failure::Usage(format!("{}: {error}", path.display())))?;
                    let dictionary = Dictionary::parse(&bytes)
                        .map_err(|error| Failure::Usage(format!("{}: {error}", path.display())))?;
                    Box::new(ReferenceBackend::new(dictionary))
                }
            };
            let input = read_input()?;
            if batch {
                return read_batch(&input, backend.as_mut(), |doc| {
                    print(&weavon_ast::json::to_json(&doc))
                });
            }
            let document = read_page(&input, page, backend.as_mut())?;
            print(&weavon_ast::json::to_json(&document))
        }
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            eprintln!("weavon-ocr: {failure}");
            ExitCode::from(failure.exit_code())
        }
    }
}

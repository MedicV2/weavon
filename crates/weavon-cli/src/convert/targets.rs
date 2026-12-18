use super::*;
use pipeline::SharedRead;
use weavon::shared::IntoText;

const MAX_OUTPUTS: usize = 16;

pub(super) fn check(settings: &Settings, inputs: &[String]) -> Result<()> {
    let outputs = &settings.native.outputs;
    if outputs.len() > MAX_OUTPUTS {
        return Err(crate::opt_err_fmt(format_args!(
            "weavon: give {MAX_OUTPUTS} outputs or fewer with -o."
        )));
    }
    if outputs.iter().any(|output| output.path.is_empty()) {
        return Err(crate::opt_err("weavon: give a file name to each -o."));
    }
    for (index, OutputFile { path: output, .. }) in outputs.iter().enumerate() {
        let problem = if output == "-" {
            "is standard output. Give a file name to each of more than one output."
        } else if Path::new(output).is_dir() {
            "is a folder. Give a file name."
        } else if output.ends_with(std::path::is_separator) {
            "ends with a path separator. Give a file name."
        } else if settings.to.is_none() && format_from_extension(output).is_none() {
            "has an extension that names no format. Give a known extension, or give the format with -t."
        } else if outputs[..index]
            .iter()
            .any(|earlier| same_file(Path::new(&earlier.path), Path::new(output)))
        {
            "is given two times."
        } else if inputs
            .iter()
            .filter(|input| *input != "-" && !is_http_url(input))
            .any(|input| same_file(Path::new(input), Path::new(output)))
        {
            "is an input file."
        } else {
            continue;
        };
        return Err(crate::opt_err_fmt(format_args!(
            "weavon: the output {output} {problem}"
        )));
    }
    if !outputs.is_empty() && settings.native.loss_report.is_some() {
        return Err(crate::opt_err(
            "weavon: --loss-report needs one output. Give one -o.",
        ));
    }
    if let Some(log) = &settings.log_file
        && settings.native.mode.is_native()
        && outputs
            .iter()
            .map(|output| &output.path)
            .chain(&settings.output_file)
            .any(|output| output != "-" && same_file(Path::new(log), Path::new(output)))
    {
        return Err(crate::opt_err_fmt(format_args!(
            "weavon: --log {log} is an output. Give the log another file name."
        )));
    }
    if settings.native.envelope {
        let single = outputs
            .is_empty()
            .then_some(settings.output_file.as_deref());
        for output in outputs
            .iter()
            .map(|output| Some(output.path.as_str()))
            .chain(single)
        {
            let extension = output
                .filter(|path| *path != "-")
                .and_then(format_from_extension);
            let to = settings.to.as_deref().or(extension).unwrap_or("html");
            let spec = input::format_spec_with_mode(to, settings.native.mode)?;
            let format = match extension {
                Some(pdf) if pdf == FormatId::Pdf.as_str() => pdf,
                _ => spec.name.as_str(),
            };
            if is_binary_format(format) {
                return Err(crate::opt_err_fmt(format_args!(
                    "weavon: --envelope needs text output, and {format} output is not text."
                )));
            }
        }
    }
    Ok(())
}

pub(super) fn convert_targets(
    settings: &Settings,
    inputs: &[String],
    data_dir: &str,
    context: &mut Context,
    process_exits: bool,
    mut input_digest: Option<&mut Option<Sha256Digest>>,
) -> Result<Converted> {
    let outputs = &settings.native.outputs;
    let mut shared = SharedRead::new(context);
    let mut converted = Vec::with_capacity(outputs.len());
    let mut messages = Vec::new();
    let mut result = Ok(());
    for (index, output) in outputs.iter().enumerate() {
        let mut target = settings.clone();
        target.native.outputs.clear();
        target.native.map = output.map.clone();
        target.output_file = Some(output.path.clone());
        if target.from.is_none() {
            target.from.clone_from(&shared.from);
        }
        shared.last = index + 1 == outputs.len();
        let exits = process_exits && shared.last;
        context.state.output_file = Some(output.path.as_str().into_text());
        context.media = weavon::MediaBag::default();
        let captures = Captures {
            shared: Some(&mut shared),
            input_digest: input_digest.as_deref_mut(),
            ..Captures::default()
        };
        let target = pipeline::convert_with_cache(
            &target, inputs, data_dir, context, captures, None, exits, false, None, None,
        );
        messages.append(&mut shared.take_log(context));
        match target {
            Ok(target) => converted.push((output.path.clone(), target)),
            Err(error) => {
                result = Err(error);
                break;
            }
        }
    }
    context.append_log(messages);
    result.map(|()| Converted::Targets {
        outputs: converted,
        media: shared.staged,
    })
}

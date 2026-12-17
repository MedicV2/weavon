mod file_access;

use std::path::Path;
use std::sync::{Arc, Mutex};

use super::*;
use crate::format::{Source, Sources};
use crate::logging::SourcePos;

#[test]
fn native_host_generates_random_bytes() {
    assert!(NativeHost.random_bytes(0).is_empty());
    let first = NativeHost.random_bytes(33);
    let second = NativeHost.random_bytes(33);
    assert_eq!(first.len(), 33);
    assert_eq!(second.len(), 33);
    assert_ne!(first, second);
    assert_ne!(first, [0; 33]);
    assert_ne!(second, [0; 33]);
}

#[test]
fn nested_holds_keep_messages_in_report_order() {
    let mut context = Context::pure();
    let message = |label: &str| LogMessage::NoTranslation(label.into());
    context.report(message("before"));
    context.hold_messages();
    context.report(message("outer first"));
    context.hold_messages();
    context.report(message("inner first"));
    context.report(message("inner second"));
    assert_eq!(
        context.release_messages(),
        [message("inner first"), message("inner second")]
    );
    context.report(message("outer second"));
    assert_eq!(context.log(), [message("before")]);
    assert_eq!(
        context.release_messages(),
        [message("outer first"), message("outer second")]
    );
    assert!(context.release_messages().is_empty());
    context.report(message("after"));
    assert_eq!(context.log(), [message("before"), message("after")]);
}

#[test]
fn term_uses_english_only_when_the_table_is_unset() {
    let mut context = Context::pure();
    assert_eq!(context.term(Term::ListOfFigures), "List of Figures");
    assert_eq!(context.term(Term::See), "see");
    assert!(context.log().is_empty());

    context.set_translations(Some([("Figure".into(), "Abbildung".into())].into()));
    assert_eq!(context.term(Term::Figure), "Abbildung");
    assert!(context.term(Term::ListOfFigures).is_empty());
    assert!(context.term(Term::ListOfFigures).is_empty());
    assert_eq!(
        context.log(),
        [
            LogMessage::NoTranslation("ListOfFigures".into()),
            LogMessage::NoTranslation("ListOfFigures".into()),
        ]
    );
}

#[test]
fn a_lazy_translation_table_loads_once_on_the_first_term() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let loads = Arc::new(AtomicUsize::new(0));
    let loader = |loads: &Arc<AtomicUsize>| -> crate::TranslationLoader {
        let loads = Arc::clone(loads);
        Box::new(move |context: &mut Context| {
            loads.fetch_add(1, Ordering::SeqCst);
            context.set_translations(Some([("Figure".into(), "Abbildung".into())].into()));
        })
    };
    let mut context = Context::pure();
    context.set_translations(Some([("Figure".into(), "Figur".into())].into()));
    context.set_lazy_translations(loader(&loads));
    assert!(context.has_pending_translations());
    assert!(context.state.translations.is_none());
    assert_eq!(loads.load(Ordering::SeqCst), 0);
    assert_eq!(context.term(Term::Figure), "Abbildung");
    assert_eq!(context.term(Term::Figure), "Abbildung");
    assert_eq!(loads.load(Ordering::SeqCst), 1);
    assert!(!context.has_pending_translations());

    // An explicit table replaces a loader that did not run.
    context.set_lazy_translations(loader(&loads));
    context.set_translations(None);
    assert_eq!(context.term(Term::Figure), "Figure");
    assert_eq!(loads.load(Ordering::SeqCst), 1);

    // A loader can report a missing table; the first term reports it once.
    context.set_lazy_translations(Box::new(|context: &mut Context| {
        context.set_translation_missing("xx".into(), "translations/xx.yaml".into());
    }));
    assert!(context.log().is_empty());
    assert!(context.term(Term::Figure).is_empty());
    assert_eq!(
        context.log(),
        [
            LogMessage::CouldNotLoadTranslations("xx".into(), "translations/xx.yaml".into()),
            LogMessage::NoTranslation("Figure".into()),
        ]
    );

    // A conversion without a term never runs the loader.
    let mut context = Context::pure();
    context.set_lazy_translations(loader(&loads));
    drop(context);
    assert_eq!(loads.load(Ordering::SeqCst), 1);
}

#[test]
fn missing_translation_is_lazy_and_restarts_with_each_phase() {
    let mut context = Context::pure();
    let load = LogMessage::CouldNotLoadTranslations("xx-ZZ".into(), "translations/xx.yaml".into());
    let term = LogMessage::NoTranslation("Figure".into());
    context.set_translation_missing("xx-ZZ".into(), "translations/xx.yaml".into());
    assert!(context.log().is_empty());
    assert!(context.term(Term::Figure).is_empty());
    assert_eq!(context.log(), [load.clone(), term.clone()]);
    assert!(context.term(Term::Figure).is_empty());
    assert_eq!(context.log(), [load.clone(), term.clone(), term.clone()]);

    context.set_translation_missing("xx-ZZ".into(), "translations/xx.yaml".into());
    assert!(context.term(Term::Figure).is_empty());
    assert_eq!(&context.log()[3..], [load, term]);

    context.set_translation_missing("xx-ZZ".into(), "translations/xx.yaml".into());
    context.set_translations(None);
    assert_eq!(context.term(Term::Figure), "Figure");
    assert_eq!(context.log().len(), 5);
}

#[test]
fn held_translation_warnings_do_not_consume_the_pending_warning() {
    let mut context = Context::pure();
    context.set_translation_missing("xx".into(), "translations/xx.yaml".into());
    let load = LogMessage::CouldNotLoadTranslations("xx".into(), "translations/xx.yaml".into());
    let term = LogMessage::NoTranslation("Figure".into());
    context.hold_messages();
    context.term(Term::Figure);
    context.term(Term::Figure);
    assert!(context.log().is_empty());
    assert_eq!(
        context.release_messages(),
        [load.clone(), term.clone(), term.clone()]
    );
    context.term(Term::Figure);
    assert_eq!(context.log(), [load, term.clone()]);
    context.hold_messages();
    context.term(Term::Figure);
    assert_eq!(context.release_messages(), [term]);
}

#[test]
fn missing_translation_reset_rearms_nested_holds_before_main_log() {
    let mut context = Context::pure();
    let first = LogMessage::CouldNotLoadTranslations("xx".into(), "translations/xx.yaml".into());
    let second = LogMessage::CouldNotLoadTranslations("yy".into(), "translations/yy.yaml".into());
    let term = LogMessage::NoTranslation("Figure".into());
    context.set_translation_missing("xx".into(), "translations/xx.yaml".into());
    context.hold_messages();
    context.term(Term::Figure);
    context.hold_messages();
    context.set_translation_missing("yy".into(), "translations/yy.yaml".into());
    context.term(Term::Figure);
    assert_eq!(context.release_messages(), [second.clone(), term.clone()]);
    context.term(Term::Figure);
    assert_eq!(
        context.release_messages(),
        [first, term.clone(), second.clone(), term.clone()]
    );
    assert!(context.log().is_empty());
    context.term(Term::Figure);
    assert_eq!(context.log(), [second, term]);
}

#[cfg(unix)]
#[test]
fn extract_media_replaces_a_hard_link_instead_of_writing_through_it() {
    let dir = std::env::temp_dir().join(format!("weavon-hard-link-{}", std::process::id()));
    let dir = dir.to_string_lossy().into_owned();
    std::fs::create_dir_all(&dir).unwrap();
    let dest = format!("{dir}/image.png");
    let original = format!("{dir}/original.png");
    std::fs::write(&original, b"original").unwrap();
    match nix::unistd::linkat(
        nix::fcntl::AT_FDCWD,
        original.as_str(),
        nix::fcntl::AT_FDCWD,
        dest.as_str(),
        nix::fcntl::AtFlags::empty(),
    ) {
        Ok(()) => {
            write_real_media_file(&dir, "image.png", b"new contents").unwrap();
            assert_eq!(std::fs::read(&original).unwrap(), b"original");
            assert_eq!(std::fs::read(&dest).unwrap(), b"new contents");
        }
        Err(nix::errno::Errno::ENOTSUP) => {
            // Some filesystems, including exFAT, do not support hard links.
            std::fs::write(&dest, b"old contents").unwrap();
            write_real_media_file(&dir, "image.png", b"new contents").unwrap();
            assert_eq!(std::fs::read(&dest).unwrap(), b"new contents");
        }
        Err(error) => panic!("{error}"),
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn process_overrides_apply_only_to_the_child() {
    let parent_dir = std::env::current_dir().unwrap();
    let child_dir = std::env::temp_dir().canonicalize().unwrap();
    let request = ProcessRequest {
        program: "sh",
        arguments: &[
            "-c".into(),
            r#"pwd -P; printf '%s\n' "$WEAVON_CHILD_TEST" "${WEAVON_CHILD_REMOVED-unset}"; cat"#
                .into(),
        ],
        input: b"input",
        working_directory: child_dir.to_str(),
        environment: &[
            ("WEAVON_CHILD_TEST".into(), Some("child".into())),
            ("WEAVON_CHILD_REMOVED".into(), None),
        ],
        max_stdout_bytes: None,
        max_stderr_bytes: None,
    };
    let mut host = NativeHost;
    host.set_environment_variable("WEAVON_CHILD_TEST", Some("host"))
        .unwrap();
    host.set_environment_variable("WEAVON_CHILD_REMOVED", Some("host"))
        .unwrap();
    let output = host.run_process_with(&request).unwrap();
    assert_eq!(output.exit_code, 0);
    assert_eq!(
        output.stdout,
        format!("{}\nchild\nunset\ninput", child_dir.display()).as_bytes()
    );
    assert_eq!(
        host.environment_variable("WEAVON_CHILD_TEST").as_deref(),
        Some("host")
    );
    assert_eq!(
        host.environment_variable("WEAVON_CHILD_REMOVED").as_deref(),
        Some("host")
    );
    assert_eq!(std::env::current_dir().unwrap(), parent_dir);
    assert!(PureHost::default().run_process_with(&request).is_err());
}

#[cfg(unix)]
#[test]
fn process_output_limits_apply_to_each_pipe() {
    let mut host = NativeHost;
    let request = ProcessRequest {
        program: "sh",
        arguments: &["-c".into(), "printf out; printf err >&2".into()],
        input: &[],
        working_directory: None,
        environment: &[],
        max_stdout_bytes: Some(3),
        max_stderr_bytes: Some(3),
    };
    let output = host.run_process_with(&request).unwrap();
    assert_eq!(output.stdout, b"out");
    assert_eq!(output.stderr, b"err");

    // The child fills one pipe and leaves the other open. It never reads stdin.
    let input = vec![0; 128 * 1024];
    for script in [
        "while :; do printf 'too much output'; done",
        "while :; do printf 'too much output' >&2; done",
    ] {
        let error = host
            .run_process_with(&ProcessRequest {
                arguments: &["-c".into(), script.into()],
                input: &input,
                ..request
            })
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::FileTooLarge);
    }
}

/// A grandchild that keeps the pipes open does not hold a timeout or a
/// cancel until it ends.
#[cfg(unix)]
#[test]
fn a_timeout_does_not_wait_for_a_grandchild_that_holds_the_pipes() {
    let request = ProcessRequest {
        program: "sh",
        arguments: &["-c".into(), "sleep 15 & sleep 15; echo late".into()],
        input: &[],
        working_directory: None,
        environment: &[],
        max_stdout_bytes: None,
        max_stderr_bytes: None,
    };
    let started = std::time::Instant::now();
    let deadline = started + std::time::Duration::from_millis(300);
    let error = NativeHost
        .run_process_until(&request, Some(deadline), None)
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    if std::env::var_os("WEAVON_TIMING").is_some() {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
    }

    let cancel = crate::CancelToken::new();
    let canceller = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        canceller.cancel();
    });
    let started = std::time::Instant::now();
    let error = NativeHost
        .run_process_until(&request, None, Some(&cancel))
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    if std::env::var_os("WEAVON_TIMING").is_some() {
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }
}

#[derive(Default)]
struct RecordingHost {
    shown: Arc<Mutex<Vec<Text>>>,
}

impl Host for RecordingHost {
    fn show_log_message(&mut self, message: &LogMessage) {
        self.shown.lock().unwrap().push(message.render());
    }
}

#[test]
fn a_copy_onto_the_same_file_keeps_its_bytes() {
    let folder = std::env::temp_dir().join(format!("weavon-core-copy-{}", std::process::id()));
    std::fs::create_dir_all(folder.join("sub")).unwrap();
    let file = folder.join("a.txt");
    std::fs::write(&file, "text").unwrap();
    let path = file.to_str().unwrap().to_owned();
    let other_form = folder.join("sub/../a.txt").to_str().unwrap().to_owned();
    let mut host = NativeHost;
    host.copy_file(&path, &path).unwrap();
    host.copy_file(&path, &other_form).unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "text");
    let copy = folder.join("b.txt").to_str().unwrap().to_owned();
    host.copy_file(&path, &copy).unwrap();
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "text");
    // A failed copy leaves the target as it was and no temporary file.
    let missing = folder.join("nosuch").to_str().unwrap().to_owned();
    assert!(host.copy_file(&missing, &copy).is_err());
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "text");
    let names: Vec<_> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with("._"))
        .collect();
    assert!(
        names.iter().all(|name| !name.starts_with(".copyFile")),
        "{names:?}"
    );
    std::fs::remove_dir_all(&folder).unwrap();
}

#[cfg(unix)]
#[test]
fn environment_text_that_is_not_utf8_gives_one_replacement_for_each_byte() {
    use std::os::unix::ffi::OsStrExt;
    let text = std::ffi::OsStr::from_bytes(b"a\xffb\xe2\xa0");
    assert_eq!(native::os_text(text), "a\u{FFFD}b\u{FFFD}\u{FFFD}");
}

#[test]
fn report_keeps_each_message_and_shows_only_the_permitted_levels() {
    let shown = Arc::new(Mutex::new(Vec::new()));
    let mut context = Context::new(Box::new(RecordingHost {
        shown: Arc::clone(&shown),
    }));
    let warning = LogMessage::DuplicateIdentifier("a".into(), SourcePos::new("", 1, 1));
    let info = LogMessage::Fetching("b".into());

    context.report(warning.clone());
    context.report(info.clone());
    assert_eq!(context.log(), [warning.clone(), info.clone()]);
    assert_eq!(*shown.lock().unwrap(), [warning.render()]);

    context.state.verbosity = Verbosity::Info;
    context.report(info.clone());
    assert_eq!(shown.lock().unwrap().len(), 2);

    context.state.verbosity = Verbosity::Error;
    context.report(warning.clone());
    assert_eq!(shown.lock().unwrap().len(), 2);
    assert_eq!(context.log().len(), 4);

    context.state.verbosity = Verbosity::Info;
    context.set_show_messages(false);
    assert!(!context.shows_messages());
    context.report(warning);
    assert_eq!(shown.lock().unwrap().len(), 2);
    assert_eq!(context.log().len(), 5);
}

#[test]
fn record_info_controls_info_messages_without_dropping_warnings_or_holds() {
    let default_ctx = Context::pure();
    assert!(default_ctx.records_info());

    let shown = Arc::new(Mutex::new(Vec::new()));
    let mut context = Context::new(Box::new(RecordingHost {
        shown: Arc::clone(&shown),
    }));
    let info = LogMessage::SkippedContent("\\foo{}".into(), SourcePos::new("a.tex", 1, 7));
    let warning = LogMessage::DuplicateIdentifier("x".into(), SourcePos::new("a.tex", 2, 1));

    // Default records Info even at Warning verbosity.
    context.report(info.clone());
    assert_eq!(context.log(), std::slice::from_ref(&info));
    assert!(shown.lock().unwrap().is_empty());

    // Disabling record_info at Warning/Error verbosity skips Info but keeps Warning.
    context.set_record_info(false);
    assert!(!context.records_info());
    context.report(info.clone());
    assert_eq!(context.log(), std::slice::from_ref(&info));
    context.report(warning.clone());
    assert_eq!(context.log(), [info.clone(), warning.clone()]);
    assert_eq!(*shown.lock().unwrap(), [warning.render()]);

    context.state.verbosity = Verbosity::Error;
    assert!(!context.records_info());
    context.report(info.clone());
    context.report(warning.clone());
    assert_eq!(
        context.log(),
        [info.clone(), warning.clone(), warning.clone()]
    );
    assert_eq!(shown.lock().unwrap().len(), 1);

    // hold_messages() always captures Info even when record_info is false.
    context.state.verbosity = Verbosity::Warning;
    context.hold_messages();
    assert!(context.records_info());
    context.report(info.clone());
    assert_eq!(context.release_messages(), std::slice::from_ref(&info));
    assert!(!context.records_info());
    assert_eq!(context.log().len(), 3);

    // Verbosity::Info still records and shows Info even when record_info is false.
    context.state.verbosity = Verbosity::Info;
    assert!(context.records_info());
    context.report(info.clone());
    assert_eq!(context.log().len(), 4);
    assert_eq!(shown.lock().unwrap().len(), 2);
}

#[test]
fn pure_host_reads_only_its_own_files() {
    let mut host = PureHost::default();
    host.files.insert("a.txt".into(), b"hello".to_vec());
    host.environment.insert("HOME".into(), "/home/u".into());
    host.time = Timestamp {
        unix_seconds: 5,
        nanoseconds: 6,
        utc_offset_minutes: 60,
    };
    let mut context = Context::new(Box::new(host));

    assert_eq!(context.read_file("a.txt").unwrap(), b"hello");
    assert!(context.host().file_exists("a.txt"));
    assert!(!context.host().file_exists("/etc/passwd"));
    let error = context.read_file("/etc/passwd").unwrap_err();
    assert_eq!(error.exit_code(), 1);
    assert_eq!(context.host().current_time().unix_seconds, 5);
    assert_eq!(
        context.host().environment_variable("HOME").as_deref(),
        Some("/home/u")
    );
    assert_eq!(context.host().environment_variable("PATH"), None);

    context.host().write_file("b.txt", b"x").unwrap();
    assert_eq!(context.read_file("b.txt").unwrap(), b"x");
}

#[test]
fn a_host_without_services_reports_each_one_as_not_available() {
    struct Bare;
    impl Host for Bare {}
    let mut host = Bare;
    assert_eq!(
        host.read_file("a").unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(
        host.write_file("a", b"").unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    assert!(!host.file_exists("a"));
    assert_eq!(host.fetch_url("http://x", &[]).unwrap_err().exit_code(), 61);
    assert_eq!(host.current_time(), Timestamp::default());
    assert_eq!(host.random_bytes(3), [0, 0, 0]);
    assert_eq!(host.environment_variable("A"), None);
    let unsupported = io::ErrorKind::Unsupported;
    assert_eq!(host.list_directory("a").unwrap_err().kind(), unsupported);
    assert_eq!(
        host.create_directory("a", true).unwrap_err().kind(),
        unsupported
    );
    assert_eq!(host.remove_file("a").unwrap_err().kind(), unsupported);
    assert_eq!(
        host.remove_directory("a", true).unwrap_err().kind(),
        unsupported
    );
    assert_eq!(host.rename("a", "b").unwrap_err().kind(), unsupported);
    assert_eq!(host.copy_file("a", "b").unwrap_err().kind(), unsupported);
    assert_eq!(host.path_kind("a", true).unwrap_err().kind(), unsupported);
    assert_eq!(host.path_times("a").unwrap_err().kind(), unsupported);
    assert_eq!(host.working_directory().unwrap_err().kind(), unsupported);
    assert_eq!(
        host.set_working_directory("a").unwrap_err().kind(),
        unsupported
    );
    assert_eq!(host.environment().unwrap_err().kind(), unsupported);
    assert_eq!(
        host.set_environment_variable("A", Some("1"))
            .unwrap_err()
            .kind(),
        unsupported
    );
    assert_eq!(
        host.run_process("true", &[], b"").unwrap_err().kind(),
        unsupported
    );
    assert_eq!(
        host.create_temporary_directory(".", "t")
            .unwrap_err()
            .kind(),
        unsupported
    );
    assert_eq!(host.processor_time().unwrap_err().kind(), unsupported);
}

#[test]
fn pure_host_answers_from_its_file_map() {
    let mut host = PureHost::default();
    for path in ["d/a.txt", "d/e/b.txt", "d.txt", "top.txt"] {
        host.files.insert(path.into(), path.as_bytes().to_vec());
    }
    assert_eq!(host.list_directory("d").unwrap(), ["a.txt", "e"]);
    assert_eq!(host.list_directory("d/").unwrap(), ["a.txt", "e"]);
    assert_eq!(host.list_directory(".").unwrap(), ["d", "d.txt", "top.txt"]);
    assert_eq!(
        host.list_directory("x").unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(host.path_kind("d", true).unwrap(), PathKind::Directory);
    assert_eq!(host.path_kind("d/e", false).unwrap(), PathKind::Directory);
    assert_eq!(host.path_kind("d.txt", true).unwrap(), PathKind::File);
    assert_eq!(host.path_kind("d/a", true).unwrap(), PathKind::Missing);
    assert_eq!(host.path_kind("e", true).unwrap(), PathKind::Missing);

    host.copy_file("top.txt", "copy.txt").unwrap();
    assert_eq!(host.files["copy.txt"], b"top.txt");
    host.rename("copy.txt", "moved.txt").unwrap();
    assert!(!host.files.contains_key("copy.txt"));
    assert_eq!(host.files["moved.txt"], b"top.txt");
    host.remove_file("moved.txt").unwrap();
    assert_eq!(
        host.path_kind("moved.txt", true).unwrap(),
        PathKind::Missing
    );
    for result in [
        host.remove_file("moved.txt"),
        host.rename("moved.txt", "x"),
        host.copy_file("moved.txt", "x"),
    ] {
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotFound);
    }
    assert_eq!(
        host.create_directory("n", false).unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );

    host.set_environment_variable("B", Some("2")).unwrap();
    host.set_environment_variable("A", Some("1")).unwrap();
    assert_eq!(
        host.environment().unwrap(),
        [("A".into(), "1".into()), ("B".into(), "2".into())]
    );
    host.set_environment_variable("A", None).unwrap();
    assert_eq!(host.environment_variable("A"), None);
    assert_eq!(host.environment().unwrap().len(), 1);
}

#[test]
fn media_bag_keeps_items_in_path_order() {
    let mut bag = MediaBag::default();
    assert!(bag.is_empty());
    let item = |byte: u8| MediaItem {
        mime_type: "image/png".into(),
        contents: vec![byte],
    };
    assert_eq!(bag.insert("b.png", item(2)), None);
    assert_eq!(bag.insert("a.png", item(1)), None);
    assert_eq!(bag.insert("a.png", item(3)), Some(item(1)));
    assert_eq!(bag.len(), 2);
    let paths: Vec<&str> = bag.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(paths, ["a.png", "b.png"]);
    assert_eq!(bag.get("a.png"), Some(&item(3)));
    assert_eq!(bag.remove("a.png"), Some(item(3)));
    assert_eq!(bag.get("a.png"), None);
}

#[test]
fn restricted_limits_are_lower_than_the_defaults() {
    let normal = Limits::default();
    let strict = Limits::restricted();
    assert!(strict.max_nesting_depth < normal.max_nesting_depth);
    assert!(strict.max_archive_size < normal.max_archive_size);
    assert!(strict.max_archive_entries < normal.max_archive_entries);
    assert!(strict.max_resource_size < normal.max_resource_size);
    assert!(strict.max_table_cells < normal.max_table_cells);
    assert!(strict.max_input_size < normal.max_input_size);
    // The macro budget stays the same, so the server output in compat mode
    // does not change.
    assert_eq!(strict.max_macro_expansions, normal.max_macro_expansions);
    assert!(strict.max_filter_steps < normal.max_filter_steps);
    assert!(
        ConversionLimits::restricted().max_xml_memory < ConversionLimits::default().max_xml_memory
    );
}

#[test]
fn a_context_keeps_the_limits_and_the_xml_memory_limit_that_it_gets() {
    let mut context = Context::pure();
    assert_eq!(context.conversion_limits(), ConversionLimits::default());
    context.set_conversion_limits(ConversionLimits::restricted());
    assert_eq!(context.limits, Limits::restricted());
    assert_eq!(context.conversion_limits(), ConversionLimits::restricted());
}

#[test]
fn restricted_limits_without_an_xml_limit_get_the_restricted_xml_limit() {
    let mut context = Context::pure();
    context.limits = Limits::restricted();
    assert_eq!(context.conversion_limits(), ConversionLimits::restricted());
    context.limits.max_archive_size = 1 << 20;
    assert_eq!(
        context.conversion_limits().max_xml_memory,
        ConversionLimits::restricted().max_xml_memory
    );
    assert!(context.limits.is_restricted());
    context.limits.max_input_size = Limits::default().max_input_size;
    assert!(!context.limits.is_restricted());
    assert_eq!(
        context.conversion_limits().max_xml_memory,
        ConversionLimits::default().max_xml_memory
    );
    let explicit = ConversionLimits::restricted().with_max_xml_memory(1 << 20);
    context.set_conversion_limits(explicit);
    context.limits = Limits::default();
    assert_eq!(context.conversion_limits().max_xml_memory, 1 << 20);
}

#[test]
fn local_server_byte_limits_follow_the_input_limit() {
    let local = ConversionLimits::local_server(10 << 20);
    assert_eq!(local.limits.max_input_size, 10 << 20);
    assert_eq!(local.limits.max_output_size, 20 << 20);
    assert_eq!(local.limits.max_archive_size, 40 << 20);
    assert_eq!(local.limits.max_resource_size, 10 << 20);
    assert_eq!(local.max_xml_memory, 40 << 20);
    assert_eq!(
        local.limits.max_table_cells,
        Limits::restricted().max_table_cells
    );
    let widest = ConversionLimits::local_server(u64::MAX);
    assert_eq!(widest.limits.max_archive_size, u64::MAX);
}

#[test]
fn native_host_reads_and_writes_real_files() {
    let dir = std::env::temp_dir().join(format!("weavon-core-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("f.txt");
    let path = path.to_str().unwrap();
    let mut context = Context::native();
    assert!(!context.host().file_exists(path));
    context.host().write_file(path, b"data").unwrap();
    assert!(context.host().file_exists(path));
    assert_eq!(context.read_file(path).unwrap(), b"data");
    assert!(context.host().current_time().unix_seconds > 1_700_000_000);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_limited_read_stops_after_the_limit() {
    let dir = scratch("limited");
    let path = format!("{dir}/f.txt");
    std::fs::write(&path, b"data").unwrap();
    let mut native = NativeHost;
    assert_eq!(native.read_file_limited(&path, 4).unwrap(), b"data");
    let error = native.read_file_limited(&path, 3).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::FileTooLarge);
    // An endless stream ends after the limit.
    #[cfg(unix)]
    assert_eq!(
        native
            .read_file_limited("/dev/zero", 10)
            .unwrap_err()
            .kind(),
        io::ErrorKind::FileTooLarge
    );
    let mut pure = PureHost::default();
    pure.files.insert("a".into(), b"data".to_vec());
    assert_eq!(pure.read_file_limited("a", 4).unwrap(), b"data");
    assert!(pure.read_file_limited("a", 3).is_err());
    let mut context = Context::new(Box::new(pure));
    let error = context.read_file_limited("a", 3).unwrap_err();
    assert_eq!(error.to_string(), "a: the file is larger than 3 bytes");
    std::fs::remove_dir_all(&dir).unwrap();
}

fn scratch(name: &str) -> String {
    let dir = std::env::temp_dir().join(format!("weavon-core-{name}-{}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir).unwrap();
    }
    std::fs::create_dir_all(&dir).unwrap();
    dir.to_str().unwrap().to_owned()
}

#[test]
fn native_host_manages_files_and_directories() {
    let dir = scratch("files");
    let mut host = NativeHost;
    let path = |name: &str| format!("{dir}/{name}");

    assert_eq!(
        host.create_directory(&path("a/b"), false)
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
    host.create_directory(&path("a/b"), true).unwrap();
    host.create_directory(&path("a/b"), true).unwrap();
    assert_eq!(
        host.create_directory(&path("a/b"), false)
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    host.write_file(&path("a/f.txt"), b"text").unwrap();
    // The system lists each entry; on exFAT, macOS adds `._` entries.
    let mut names = host.list_directory(&path("a")).unwrap();
    names.retain(|name| !name.starts_with("._"));
    names.sort();
    assert_eq!(names, ["b", "f.txt"]);
    assert_eq!(
        host.list_directory(&path("none")).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );

    assert_eq!(
        host.path_kind(&path("a"), true).unwrap(),
        PathKind::Directory
    );
    assert_eq!(
        host.path_kind(&path("a/f.txt"), false).unwrap(),
        PathKind::File
    );
    assert_eq!(
        host.path_kind(&path("none"), true).unwrap(),
        PathKind::Missing
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(path("a/f.txt"), path("link")).unwrap();
        std::os::unix::fs::symlink(path("none"), path("dangling")).unwrap();
        assert_eq!(
            host.path_kind(&path("link"), false).unwrap(),
            PathKind::SymbolicLink
        );
        assert_eq!(host.path_kind(&path("link"), true).unwrap(), PathKind::File);
        assert_eq!(
            host.path_kind(&path("dangling"), false).unwrap(),
            PathKind::SymbolicLink
        );
        assert_eq!(
            host.path_kind(&path("dangling"), true).unwrap(),
            PathKind::Missing
        );
    }

    let times = host.path_times(&path("a/f.txt")).unwrap();
    assert!(times.modified.unix_seconds > 1_700_000_000);
    assert!(times.accessed.unix_seconds > 1_700_000_000);
    assert_eq!(
        host.path_times(&path("none")).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );

    host.copy_file(&path("a/f.txt"), &path("copy.txt")).unwrap();
    assert_eq!(host.read_file(&path("copy.txt")).unwrap(), b"text");
    host.rename(&path("copy.txt"), &path("moved.txt")).unwrap();
    assert_eq!(
        host.path_kind(&path("copy.txt"), true).unwrap(),
        PathKind::Missing
    );
    assert_eq!(host.read_file(&path("moved.txt")).unwrap(), b"text");
    host.remove_file(&path("moved.txt")).unwrap();
    assert_eq!(
        host.remove_file(&path("moved.txt")).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(
        host.rename(&path("moved.txt"), &path("x"))
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(
        host.copy_file(&path("moved.txt"), &path("x"))
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );

    assert!(host.remove_directory(&path("a"), false).is_err());
    host.remove_directory(&path("a/b"), false).unwrap();
    host.remove_directory(&path("a"), true).unwrap();
    assert_eq!(host.path_kind(&path("a"), true).unwrap(), PathKind::Missing);

    let first = host.create_temporary_directory(&dir, "tpl").unwrap();
    let second = host.create_temporary_directory(&dir, "tpl").unwrap();
    assert_ne!(first, second);
    for made in [&first, &second] {
        let made_path = Path::new(made);
        assert_eq!(made_path.parent(), Some(Path::new(&dir)));
        let suffix = made_path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix("tpl-"))
            .unwrap();
        assert_eq!(suffix.len(), 16);
        assert!(suffix.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(host.path_kind(made, true).unwrap(), PathKind::Directory);
    }
    assert_eq!(
        host.create_temporary_directory(&path("none"), "tpl")
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn native_host_changes_the_working_directory() {
    let dir = scratch("cwd");
    let mut host = NativeHost;
    let before = host.working_directory().unwrap();
    host.set_working_directory(&dir).unwrap();
    let inside = host.working_directory().unwrap();
    host.set_working_directory(&before).unwrap();
    let canonical = std::fs::canonicalize(&dir).unwrap();
    assert_eq!(std::fs::canonicalize(&inside).unwrap(), canonical);
    assert_eq!(host.working_directory().unwrap(), before);
    assert_eq!(
        host.set_working_directory(&format!("{dir}/none"))
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn native_host_runs_a_process_with_input_and_the_changed_environment() {
    let mut host = NativeHost;
    let shell = |host: &mut NativeHost, script: &str, input: &[u8]| {
        host.run_process("sh", &["-c".into(), script.into()], input)
            .unwrap()
    };
    let output = shell(&mut host, "cat; printf err >&2; exit 3", b"abc");
    assert_eq!(
        output,
        ProcessOutput {
            exit_code: 3,
            stdout: b"abc".to_vec(),
            stderr: b"err".to_vec(),
        }
    );
    let large = vec![b'x'; 1 << 20];
    assert_eq!(shell(&mut host, "cat", &large).stdout.len(), large.len());
    assert_eq!(shell(&mut host, "exit 0", &large).exit_code, 0);
    assert_eq!(shell(&mut host, "kill -9 $$", b"").exit_code, -9);
    assert_eq!(
        host.run_process("weavon-no-such-program", &[], b"")
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );

    let name = "WEAVON_CORE_HOST_TEST";
    let show = "printf %s \"${WEAVON_CORE_HOST_TEST-unset}\"";
    host.set_environment_variable(name, Some("v=1")).unwrap();
    assert_eq!(host.environment_variable(name).as_deref(), Some("v=1"));
    assert!(
        host.environment()
            .unwrap()
            .contains(&(name.into(), "v=1".into()))
    );
    assert_eq!(shell(&mut host, show, b"").stdout, b"v=1");
    host.set_environment_variable(name, None).unwrap();
    assert_eq!(host.environment_variable(name), None);
    assert!(host.environment().unwrap().iter().all(|(n, _)| n != name));
    assert_eq!(shell(&mut host, show, b"").stdout, b"unset");
    assert!(host.environment().unwrap().iter().any(|(n, _)| n == "PATH"));
    for (bad, value) in [("", Some("1")), ("A=B", Some("1")), ("A", Some("\0"))] {
        assert_eq!(
            host.set_environment_variable(bad, value)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }
}

#[cfg(any(
    windows,
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple",
    target_os = "freebsd",
    target_os = "dragonfly",
    target_os = "netbsd",
    target_os = "openbsd",
))]
#[test]
fn native_host_gives_a_processor_time_that_does_not_decrease() {
    let first = NativeHost.processor_time().unwrap();
    let mut spin = 0u64;
    for index in 0..2_000_000u64 {
        spin = spin.wrapping_mul(31).wrapping_add(index);
    }
    std::hint::black_box(spin);
    let second = NativeHost.processor_time().unwrap();
    assert!(second >= first);
    assert!(second > std::time::Duration::ZERO);
    let scoped_first = ScopedNativeHost::new().processor_time().unwrap();
    let scoped_second = ScopedNativeHost::new().processor_time().unwrap();
    assert!(scoped_first >= second);
    assert!(scoped_second >= scoped_first);
}

#[cfg(not(any(
    windows,
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple",
    target_os = "freebsd",
    target_os = "dragonfly",
    target_os = "netbsd",
    target_os = "openbsd",
)))]
#[test]
fn native_host_has_no_safe_processor_clock_on_this_system() {
    assert_eq!(
        NativeHost.processor_time().unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
}

#[test]
fn the_network_of_the_native_host_is_disabled_by_default() {
    assert_eq!(
        ConfiguredNativeHost::default().network(),
        NetworkPolicy::Disabled
    );
    for error in [
        NativeHost
            .fetch_url("http://127.0.0.1:9/", &[])
            .unwrap_err(),
        ConfiguredNativeHost::default()
            .fetch_url("http://127.0.0.1:9/", &[])
            .unwrap_err(),
    ] {
        assert_eq!(error.exit_code(), 61);
        assert!(
            error
                .to_string()
                .contains("network access is not available")
        );
    }
    // Each host has its own policy: an enabled host does not enable
    // another host.
    let enabled = ConfiguredNativeHost::new(NetworkPolicy::Enabled);
    assert_eq!(enabled.network(), NetworkPolicy::Enabled);
    assert!(enabled.supports_single_hop_fetch());
    assert_eq!(
        ConfiguredNativeHost::default().network(),
        NetworkPolicy::Disabled
    );
}

#[test]
fn sources_borrow_one_text_that_ends_with_a_newline() {
    use std::borrow::Cow;
    let cases: [(Sources, &str, bool); 5] = [
        (Sources(Vec::new()), "", true),
        (Sources::from_text(""), "", true),
        (Sources::from_text("a\n"), "a\n", true),
        (Sources::from_text("a"), "a\n", false),
        (
            Sources(vec![
                Source {
                    name: "x".into(),
                    text: "a\n".into(),
                },
                Source {
                    name: "y".into(),
                    text: "b".into(),
                },
            ]),
            "a\n\nb\n",
            false,
        ),
    ];
    for (sources, expected, borrowed) in cases {
        let text = sources.as_cow();
        assert_eq!(text, expected);
        assert_eq!(text, sources.concat().as_str());
        assert_eq!(matches!(text, Cow::Borrowed(_)), borrowed, "{expected:?}");
    }
}

/// A small HTTP server on 127.0.0.1 for the tests of the `curl` transport.
/// It answers each connection by path, until the test process ends.
fn start_http_server() -> u16 {
    use std::io::{BufRead, BufReader, Write};
    let Ok(listener) = std::net::TcpListener::bind("127.0.0.1:0") else {
        return 0;
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(&stream);
            let mut request_line = String::new();
            if reader.read_line(&mut request_line).is_err() {
                continue;
            }
            let mut token = String::new();
            let mut agent = String::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':') {
                    if name.eq_ignore_ascii_case("x-token") {
                        token = value.trim().to_owned();
                    } else if name.eq_ignore_ascii_case("user-agent") {
                        agent = value.trim().to_owned();
                    }
                }
            }
            let path = request_line.split(' ').nth(1).unwrap_or("/").to_owned();
            let (status, location, body) = match path.as_str() {
                "/escape" => (
                    302,
                    format!("http://localhost:{port}/secret"),
                    String::new(),
                ),
                "/relative" => (301, "/ok".to_owned(), String::new()),
                "/loop" => (302, "/loop".to_owned(), String::new()),
                "/file" => (302, "file:///etc/passwd".to_owned(), String::new()),
                "/ok" => (200, String::new(), format!("token={token};agent={agent}")),
                "/big" => (200, String::new(), "x".repeat(4096)),
                "/secret" => (200, String::new(), "secret".to_owned()),
                _ => (404, String::new(), "missing".to_owned()),
            };
            let mut response = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n",
                body.len()
            );
            if !location.is_empty() {
                response.push_str(&format!("Location: {location}\r\n"));
            }
            response.push_str("\r\n");
            response.push_str(&body);
            let mut stream = &stream;
            let _ = stream.write_all(response.as_bytes());
        }
    });
    port
}

fn curl_is_available() -> bool {
    std::process::Command::new("curl")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

/// A host whose fetch sends one request through `curl`, as the native host
/// does with the network enabled, but without the policy of the process.
struct CurlHost;

impl Host for CurlHost {
    fn supports_single_hop_fetch(&self) -> bool {
        true
    }

    fn fetch(&mut self, request: &FetchRequest<'_>) -> Result<FetchResponse> {
        assert_eq!(
            request.max_redirects, 0,
            "the policy host follows redirects"
        );
        super::net::curl_fetch_once(
            &mut NativeHost,
            request,
            Some(FetchRequest::DEFAULT_IDLE_TIMEOUT),
        )
    }
}

#[test]
fn curl_transport_sends_headers_on_standard_input_and_follows_redirects_in_rust() {
    if !curl_is_available() {
        return;
    }
    let port = start_http_server();
    assert_ne!(port, 0);
    let base = format!("http://127.0.0.1:{port}");
    let headers = [(Text::from("X-Token"), Text::from("s3cret"))];

    let ok = format!("{base}/ok");
    let response = super::net::curl_fetch_once(
        &mut NativeHost,
        &FetchRequest::new(&ok, &headers),
        Some(FetchRequest::DEFAULT_IDLE_TIMEOUT),
    )
    .unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(response.content_type.as_deref(), Some("text/plain"));
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        format!("token=s3cret;agent={}", super::net::USER_AGENT)
    );

    let relative = format!("{base}/relative");
    let followed = follow_redirects(
        &FetchRequest::new(&relative, &headers),
        |hop| {
            super::net::curl_fetch_once(
                &mut NativeHost,
                hop,
                Some(FetchRequest::DEFAULT_IDLE_TIMEOUT),
            )
        },
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(followed.status, 200);
    assert_eq!(followed.final_url, ok);

    let missing = format!("{base}/nothing");
    let not_found = super::net::curl_fetch_once(
        &mut NativeHost,
        &FetchRequest::new(&missing, &[]),
        Some(FetchRequest::DEFAULT_IDLE_TIMEOUT),
    )
    .unwrap();
    assert_eq!(not_found.status, 404);

    let big = format!("{base}/big");
    let limited = FetchRequest {
        max_bytes: 100,
        ..FetchRequest::new(&big, &[])
    };
    let error = super::net::curl_fetch_once(
        &mut NativeHost,
        &limited,
        Some(FetchRequest::DEFAULT_IDLE_TIMEOUT),
    )
    .unwrap_err();
    assert!(error.to_string().contains("exceeds 100 bytes"), "{error}");
}

#[derive(Default)]
struct IdleRecorder(Vec<Option<std::time::Duration>>);

impl Host for IdleRecorder {
    fn supports_single_hop_fetch(&self) -> bool {
        true
    }

    fn fetch_with_idle(
        &mut self,
        request: &FetchRequest<'_>,
        idle_timeout: Option<std::time::Duration>,
    ) -> Result<FetchResponse> {
        self.0.push(idle_timeout);
        Ok(FetchResponse {
            status: 200,
            body: Vec::new(),
            content_type: None,
            final_url: request.url.into(),
            location: None,
        })
    }
}

#[test]
fn wrapping_hosts_give_the_idle_timeout_to_the_inner_host() {
    let request = FetchRequest::new("http://127.0.0.1/a", &[]);
    let quick = Some(std::time::Duration::from_secs(1));
    let policy = CapabilityPolicy::deny_all().allow_network_host("127.0.0.1");
    let mut checked = PolicyHost::new(IdleRecorder::default(), policy);
    checked.fetch_with_idle(&request, quick).unwrap();
    checked.fetch(&request).unwrap();
    assert_eq!(
        checked.inner().0,
        [quick, Some(FetchRequest::DEFAULT_IDLE_TIMEOUT)]
    );
    let (mut recording, _) = crate::context::RecordingHost::new(IdleRecorder::default());
    recording.fetch_with_idle(&request, None).unwrap();
    assert_eq!(recording.inner().0, [None]);
}

#[test]
fn policy_host_checks_each_redirect_hop_against_the_allow_list() {
    if !curl_is_available() {
        return;
    }
    let port = start_http_server();
    assert_ne!(port, 0);
    let base = format!("http://127.0.0.1:{port}");
    let policy = CapabilityPolicy::deny_all().allow_network_host("127.0.0.1");
    let mut host = PolicyHost::new(CurlHost, policy);

    let (body, mime) = host.fetch_url(&format!("{base}/relative"), &[]).unwrap();
    assert!(String::from_utf8_lossy(&body).starts_with("token=;agent=weavon/"));
    assert_eq!(mime.as_deref(), Some("text/plain"));

    // The server sends the client to `localhost`, a name outside the list.
    let escape = host.fetch_url(&format!("{base}/escape"), &[]).unwrap_err();
    let Error::Http { url, message } = &escape else {
        panic!("{escape}");
    };
    assert_eq!(url.as_str(), format!("http://localhost:{port}/secret"));
    assert_eq!(message, "the capability policy does not permit this fetch");

    let file = host.fetch_url(&format!("{base}/file"), &[]).unwrap_err();
    assert!(file.to_string().contains("is not valid"), "{file}");
    let endless = host.fetch_url(&format!("{base}/loop"), &[]).unwrap_err();
    assert!(
        endless.to_string().contains("too many redirects"),
        "{endless}"
    );
    let missing = host.fetch_url(&format!("{base}/none"), &[]).unwrap_err();
    assert!(missing.to_string().contains("HTTP status 404"), "{missing}");

    let one_hop = host
        .fetch(&FetchRequest::new(&format!("{base}/escape"), &[]).no_redirects())
        .unwrap();
    assert_eq!(one_hop.status, 302);
    assert_eq!(
        one_hop.location.as_deref(),
        Some(format!("http://localhost:{port}/secret").as_str())
    );
}

#[test]
fn policy_host_compares_ip_addresses_in_canonical_form() {
    struct Echo;
    impl Host for Echo {
        fn supports_single_hop_fetch(&self) -> bool {
            true
        }
        fn fetch_url(&mut self, url: &str, _: &[(Text, Text)]) -> Result<(Vec<u8>, Option<Text>)> {
            Ok((url.as_bytes().to_vec(), None))
        }
    }
    let policy = CapabilityPolicy::deny_all()
        .allow_network_host("::1")
        .allow_network_host("Example.ORG");
    let mut host = PolicyHost::new(Echo, policy);
    assert!(host.fetch_url("http://[0:0::1]:8080/a", &[]).is_ok());
    assert!(host.fetch_url("https://example.org./a", &[]).is_ok());
    assert!(host.fetch_url("http://[::2]/a", &[]).is_err());
    assert!(host.fetch_url("http://2130706433/", &[]).is_err());
}

#[test]
fn a_new_context_is_in_compat_mode_with_empty_native_state() {
    let context = Context::pure();
    assert_eq!(context.compat_mode(), crate::CompatMode::Pandoc3_14);
    assert!(context.source_map().is_empty());
    assert!(context.span_table().is_empty());
    assert!(context.diagnostics().is_empty());
    assert!(context.cancel_token().is_none());
    assert!(context.progress_sink().is_none());
    let mut context = context.with_compat(crate::CompatMode::Native);
    assert!(context.compat_mode().is_native());
    context.set_compat_mode(crate::CompatMode::Pandoc3_14);
    assert!(context.compat_mode().is_compat());
}

#[test]
fn the_context_keeps_spans_and_diagnostics() {
    let mut context = Context::pure().with_compat(crate::CompatMode::Native);
    let file = context.source_map_mut().add_file("a.md", "text\n");
    let span = crate::ByteSpan::new(file, 0, 4);
    let path = crate::NodePath::from_indices([1]);
    context.span_table_mut().insert(
        path.clone(),
        crate::NodeKind::Para,
        crate::SourceSpan::new(0, 4),
    );
    assert_eq!(
        context.span_table().get(&path),
        Some(crate::SourceSpan::new(0, 4))
    );
    assert!(!context.track_source_spans());
    assert!(context.span_recorder().is_none());
    context.set_track_source_spans(true);
    let mut recorder = context.span_recorder();
    if let Some(recorder) = recorder.as_mut() {
        recorder.record(
            crate::NodeKind::HorizontalRule,
            crate::SourceSpan::new(0, 3),
        );
    }
    context.store_spans(recorder, &[weavon_ast::Block::HorizontalRule]);
    assert_eq!(
        context
            .span_table()
            .get(&crate::NodePath::from_indices([0])),
        Some(crate::SourceSpan::new(0, 3))
    );
    context.emit_diagnostic(crate::Diagnostic::warning("w", "m").with_span(span));
    assert_eq!(context.diagnostics().len(), 1);
    let text = crate::render_human(context.diagnostics(), context.source_map(), false);
    assert!(text.contains(" --> a.md:1:1"), "{text}");
    context.clear_diagnostics();
    assert!(context.diagnostics().is_empty());
}

#[test]
fn a_cancel_token_stops_the_conversion_at_the_next_check() {
    let mut context = Context::pure();
    assert_eq!(context.check_deadline(), Ok(()));
    let token = crate::CancelToken::new();
    context.set_cancel_token(Some(token.clone()));
    assert_eq!(context.check_deadline(), Ok(()));
    token.cancel();
    assert!(context.is_cancelled());
    assert_eq!(context.check_deadline(), Err(Error::Cancelled));
    context.set_cancel_token(None);
    assert_eq!(context.check_deadline(), Ok(()));
}

#[test]
fn the_progress_sink_gets_each_event() {
    use crate::{ProgressEvent, ProgressSink, Stage};
    let mut context = Context::pure();
    context.report_progress(&ProgressEvent::new(Stage::Read));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let record = Arc::clone(&seen);
    let sink: Arc<dyn ProgressSink> = Arc::new(move |event: &ProgressEvent| {
        record.lock().unwrap().push(event.stage);
    });
    context.set_progress_sink(Some(sink));
    context.report_progress(&ProgressEvent::new(Stage::Read));
    context.report_progress(&ProgressEvent::new(Stage::Write).with_file(0, 2));
    assert_eq!(*seen.lock().unwrap(), [Stage::Read, Stage::Write]);
}

#[test]
fn source_date_epoch_reads_the_host_only_in_native_mode() {
    let host = || {
        let mut host = PureHost::default();
        host.environment
            .insert("SOURCE_DATE_EPOCH".into(), " 1700000000\n".into());
        Box::new(host)
    };
    let mut compat = Context::new(host());
    assert_eq!(compat.source_date_epoch(), None);
    compat.set_source_date_epoch(Some(5));
    assert_eq!(compat.source_date_epoch(), Some(5));

    let mut native = Context::new(host()).with_compat(crate::CompatMode::Native);
    assert_eq!(native.source_date_epoch(), Some(1_700_000_000));
    native.set_source_date_epoch(None);
    assert_eq!(native.source_date_epoch(), None);

    let mut bad = PureHost::default();
    bad.environment
        .insert("SOURCE_DATE_EPOCH".into(), "soon".into());
    let mut native = Context::new(Box::new(bad)).with_compat(crate::CompatMode::Native);
    assert_eq!(native.source_date_epoch(), None);
}

fn redirect_to(status: u16, location: Option<&str>) -> FetchResponse {
    FetchResponse {
        status,
        body: Vec::new(),
        content_type: None,
        final_url: Text::default(),
        location: location.map(Text::from),
    }
}

#[test]
fn policy_host_refuses_a_host_that_can_follow_redirects_itself() {
    // A host with only `fetch_url` can follow redirects that the policy
    // never sees, so the policy host sends it no request.
    struct Legacy(Arc<Mutex<u32>>);
    impl Host for Legacy {
        fn fetch_url(&mut self, url: &str, _: &[(Text, Text)]) -> Result<(Vec<u8>, Option<Text>)> {
            *self.0.lock().unwrap() += 1;
            Ok((url.as_bytes().to_vec(), None))
        }
    }
    let calls = Arc::new(Mutex::new(0));
    let policy = CapabilityPolicy::deny_all().allow_network_host("example.org");
    let mut host = PolicyHost::new(Legacy(Arc::clone(&calls)), policy);
    assert!(!Legacy(Arc::clone(&calls)).supports_single_hop_fetch());
    let error = host.fetch_url("https://example.org/a", &[]).unwrap_err();
    assert!(
        error.to_string().contains("cannot check the redirects"),
        "{error}"
    );
    assert_eq!(*calls.lock().unwrap(), 0);
    // Each wrapper gives the answer of its inner host.
    assert!(host.supports_single_hop_fetch());
    assert!(
        !super::RecordingHost::new(Legacy(Arc::clone(&calls)))
            .0
            .supports_single_hop_fetch()
    );
    assert!(
        super::RecordingHost::new(PureHost::default())
            .0
            .supports_single_hop_fetch()
    );
    assert!(NativeHost.supports_single_hop_fetch());
}

#[test]
fn a_redirect_to_another_origin_removes_the_credentials() {
    let headers = [
        (Text::from("Authorization"), Text::from("Bearer t")),
        (Text::from("cookie"), Text::from("s=1")),
        (Text::from("PROXY-AUTHORIZATION"), Text::from("Basic x")),
        (Text::from("Accept"), Text::from("image/png")),
    ];
    let request = FetchRequest::new("https://a.example/1", &headers);
    let mut seen: Vec<(String, Vec<String>)> = Vec::new();
    follow_redirects(
        &request,
        |hop| {
            seen.push((
                hop.url.to_owned(),
                hop.headers
                    .iter()
                    .map(|(name, _)| name.to_string())
                    .collect(),
            ));
            Ok(match hop.url {
                // The same origin keeps each header.
                "https://a.example/1" => redirect_to(302, Some("/2")),
                // Another port is another origin.
                "https://a.example/2" => redirect_to(302, Some("https://a.example:8443/3")),
                // Back to the first origin: the credentials stay removed.
                "https://a.example:8443/3" => redirect_to(302, Some("https://a.example/4")),
                _ => redirect_to(200, None),
            })
        },
        |_| Ok(()),
    )
    .unwrap();
    let all = ["Authorization", "cookie", "PROXY-AUTHORIZATION", "Accept"];
    assert_eq!(
        seen,
        vec![
            (
                "https://a.example/1".to_owned(),
                all.iter().map(|s| (*s).to_owned()).collect()
            ),
            (
                "https://a.example/2".to_owned(),
                all.iter().map(|s| (*s).to_owned()).collect()
            ),
            (
                "https://a.example:8443/3".to_owned(),
                vec!["Accept".to_owned()]
            ),
            ("https://a.example/4".to_owned(), vec!["Accept".to_owned()]),
        ]
    );
    // Another scheme and another host are other origins too.
    for target in ["http://a.example/x", "https://b.example/x"] {
        let mut last = Vec::new();
        follow_redirects(
            &request,
            |hop| {
                last = hop.headers.to_vec();
                Ok(if hop.url == request.url {
                    redirect_to(301, Some(target))
                } else {
                    redirect_to(200, None)
                })
            },
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(last.len(), 1, "{target}");
    }
}

#[test]
fn the_time_limit_covers_the_full_redirect_chain() {
    let timeout = std::time::Duration::from_millis(400);
    let request = FetchRequest {
        timeout: Some(timeout),
        ..FetchRequest::new("https://a.example/0", &[])
    };
    let mut limits = Vec::new();
    let error = follow_redirects(
        &request,
        |hop| {
            limits.push(hop.timeout);
            std::thread::sleep(std::time::Duration::from_millis(150));
            Ok(redirect_to(302, Some("/again")))
        },
        |_| Ok(()),
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("exceeded its time limit"),
        "{error}"
    );
    // Three hops of 150 ms use the 400 ms, not ten hops of 400 ms each.
    assert!((2..=3).contains(&limits.len()), "{limits:?}");
    assert_eq!(
        limits.first().copied().flatten().map(|t| t <= timeout),
        Some(true)
    );
    let times: Vec<_> = limits.iter().flatten().collect();
    assert!(times.windows(2).all(|pair| pair[1] < pair[0]), "{times:?}");
}

#[test]
fn ssrf_protection_checks_each_address_and_pins_it() {
    use std::net::IpAddr;
    let ip = |text: &str| text.parse::<IpAddr>().unwrap();
    let no_dns = |_: &str, _: u16| -> io::Result<Vec<IpAddr>> {
        panic!("a literal address needs no resolver")
    };
    let pin = |url: &str, policy| super::net::pin_address(url, policy, no_dns);
    // The default policy checks nothing.
    assert_eq!(pin("http://10.0.0.1/", AddressPolicy::Any).unwrap(), None);
    for url in [
        "http://[fe80::1%25en0]/a",
        "http://[fe80::1%en0]:80/a",
        "http://[::ffff:127.0.0.1]/a",
        "http://[::ffff:169.254.169.254]/a",
        "http://[::127.0.0.1]/a",
        "http://[64:ff9b::a00:1]/a",
        "http://[2002:a00:1::]/a",
        "http://[fc00::1]/a",
        "http://[fe80::1]/a",
        "http://169.254.169.254/latest/meta-data/",
        "http://10.0.0.1/",
        "http://100.64.0.1/",
        "http://0.0.0.0/",
        "http://127.0.0.1/",
        "http://[::1]/",
        "http://0x7f000001/",
        "http://2130706433/",
        "http://127.1/",
        "http://0177.0.0.1/",
        "http://a%2eb.example/",
        "ftp://example.org/",
    ] {
        assert!(pin(url, AddressPolicy::Public).is_err(), "{url}");
    }
    assert!(
        pin("http://127.0.0.1:8080/", AddressPolicy::PublicOrLoopback)
            .unwrap()
            .is_some()
    );
    assert!(
        pin("http://[::1]/", AddressPolicy::PublicOrLoopback)
            .unwrap()
            .is_some()
    );
    assert!(
        pin(
            "http://[::ffff:127.0.0.1]/",
            AddressPolicy::PublicOrLoopback
        )
        .is_ok()
    );
    assert!(pin("http://10.0.0.1/", AddressPolicy::PublicOrLoopback).is_err());
    assert!(
        pin("https://93.184.216.34/", AddressPolicy::Public)
            .unwrap()
            .is_some()
    );

    // A host name: each address of the answer must pass.
    let answer = |addresses: Vec<IpAddr>| {
        move |host: &str, port: u16| -> io::Result<Vec<IpAddr>> {
            assert_eq!((host, port), ("cdn.example", 443));
            Ok(addresses)
        }
    };
    let pinned = super::net::pin_address(
        "https://CDN.example/a.png",
        AddressPolicy::Public,
        answer(vec![ip("93.184.216.34"), ip("2606:2800:220:1::1")]),
    )
    .unwrap()
    .unwrap();
    let request =
        FetchRequest::new("https://cdn.example/a.png", &[]).with_addresses(AddressPolicy::Public);
    let arguments = super::net::curl_arguments_for_test(
        &request,
        Some(FetchRequest::DEFAULT_IDLE_TIMEOUT),
        Some(&pinned),
    );
    assert!(
        arguments
            .windows(2)
            .any(|pair| pair[0] == "--resolve" && pair[1] == "cdn.example:443:93.184.216.34"),
        "{arguments:?}"
    );
    assert!(
        arguments
            .windows(2)
            .any(|pair| pair[0] == "--noproxy" && pair[1] == "*")
    );
    assert!(
        super::net::pin_address(
            "https://cdn.example/a.png",
            AddressPolicy::Public,
            answer(vec![ip("93.184.216.34"), ip("169.254.169.254")]),
        )
        .is_err()
    );
    assert!(
        super::net::pin_address(
            "https://cdn.example/a.png",
            AddressPolicy::Public,
            answer(vec![]),
        )
        .is_err()
    );
    // Without a policy, `curl` gets no `--resolve` and keeps the proxy.
    let plain = super::net::curl_arguments_for_test(
        &FetchRequest::new("https://cdn.example/", &[]),
        Some(FetchRequest::DEFAULT_IDLE_TIMEOUT),
        None,
    );
    assert!(!plain.iter().any(|a| a == "--resolve" || a == "--noproxy"));
}

#[test]
fn curl_connects_only_to_the_checked_address() {
    if !curl_is_available() {
        return;
    }
    let port = start_http_server();
    assert_ne!(port, 0);
    let ok = format!("http://127.0.0.1:{port}/ok");
    let public = FetchRequest::new(&ok, &[]).with_addresses(AddressPolicy::Public);
    let error = super::net::curl_fetch_once(
        &mut NativeHost,
        &public,
        Some(FetchRequest::DEFAULT_IDLE_TIMEOUT),
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("not a public address"),
        "{error}"
    );
    // The test toggle permits the loopback server.
    let local = public.with_addresses(AddressPolicy::PublicOrLoopback);
    assert_eq!(
        super::net::curl_fetch_once(
            &mut NativeHost,
            &local,
            Some(FetchRequest::DEFAULT_IDLE_TIMEOUT)
        )
        .unwrap()
        .status,
        200
    );
    // A name connects to the address that the check resolved, not to a
    // second answer of the DNS.
    let named = format!("http://pinned.invalid:{port}/ok");
    let request = FetchRequest::new(&named, &[]).with_addresses(AddressPolicy::PublicOrLoopback);
    let response = super::net::curl_fetch_once_with(
        &mut NativeHost,
        &request,
        Some(FetchRequest::DEFAULT_IDLE_TIMEOUT),
        |host, _| {
            assert_eq!(host, "pinned.invalid");
            Ok(vec!["127.0.0.1".parse().unwrap()])
        },
    )
    .unwrap();
    assert_eq!(response.status, 200);
}

#[test]
fn open_regular_nofollow_reads_regular_and_rejects_dir_and_symlink() {
    let dir = std::env::temp_dir().join(format!(
        "weavon-nofollow-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("regular.txt");
    std::fs::write(&file, b"hello").unwrap();

    assert_eq!(
        super::read_regular_nofollow_file(&file, Some(10)).unwrap(),
        b"hello"
    );
    assert_eq!(
        super::read_regular_nofollow_file(&file, Some(2))
            .unwrap_err()
            .kind(),
        io::ErrorKind::FileTooLarge
    );
    assert_eq!(
        super::open_regular_nofollow(&dir).unwrap_err().kind(),
        io::ErrorKind::IsADirectory
    );
    let file_meta = std::fs::symlink_metadata(&file).unwrap();
    assert!(super::files::check_nofollow_symlink_metadata(&file, &file_meta).is_ok());
    let dir_meta = std::fs::symlink_metadata(&dir).unwrap();
    assert_eq!(
        super::files::check_nofollow_symlink_metadata(&dir, &dir_meta)
            .unwrap_err()
            .kind(),
        io::ErrorKind::IsADirectory
    );
    #[cfg(unix)]
    {
        let link = dir.join("link.txt");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert!(super::open_regular_nofollow(&link).is_err());
        let link_meta = std::fs::symlink_metadata(&link).unwrap();
        assert_eq!(
            super::files::check_nofollow_symlink_metadata(&link, &link_meta)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }
    #[cfg(windows)]
    {
        let link = dir.join("link.txt");
        if std::os::windows::fs::symlink_file(&file, &link).is_ok() {
            assert_eq!(
                super::open_regular_nofollow(&link).unwrap_err().kind(),
                io::ErrorKind::PermissionDenied
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn canonical_windows_paths_lose_the_verbatim_prefix_only_when_the_plain_form_is_the_same_file() {
    use files::without_verbatim_prefix as plain;
    assert_eq!(
        plain(r"\\?\C:\Users\runneradmin\AppData\Local\Temp").as_deref(),
        Some(r"C:\Users\runneradmin\AppData\Local\Temp")
    );
    assert_eq!(plain(r"\\?\d:\").as_deref(), Some(r"d:\"));
    assert_eq!(plain(r"\\?\C:\éé").as_deref(), Some(r"C:\éé"));
    assert_eq!(
        plain(r"\\?\UNC\server\share\dir").as_deref(),
        Some(r"\\server\share\dir")
    );
    for kept in [
        "/tmp/dir",
        r"C:\plain",
        r"\\?\Volume{0b1e}\dir",
        r"\\?\C:\dir\name.",
        r"\\?\C:\dir\name ",
        r"\\?\C:\dir\..\x",
        r"\\?\C:\dir\nul.txt",
        r"\\?\C:\dir\COM1",
        "\\\\?\\C:\\dir\\COM\u{b9}",
        r"\\?\C:\a/b",
        r"\\?\C:\dir\\x",
        r"\\?\C:\dir\",
        r"\\?\UNC\",
        r"\\?\UNC\server",
        r"\\?\UNC\server\",
        r"\\?\UNC\\share\dir",
        r"\\?\UNC\.\C:\dir",
        r"\\?\UNC\?\C:\dir",
        r"\\?\UNC\server\share\\dir",
    ] {
        assert_eq!(plain(kept), None, "{kept}");
    }
    let long = format!(r"\\?\C:\{}", "a".repeat(300));
    assert_eq!(plain(&long), None);
}

#[test]
fn a_cancel_token_stops_the_template_renders() {
    let source = "$for(list)$$it$\n$endfor$$body$";
    let template =
        weavon_templates::Template::compile("t", source, 16, &mut |_| Err::<String, ()>(()))
            .expect("the template compiles");
    let mut fields = weavon_templates::Context::new();
    fields.insert(
        "list",
        weavon_templates::Val::List(vec!["a".into(), "b".into()]),
    );
    let mut whole = fields.clone();
    whole.insert("body", weavon_layout::literal("c"));
    let mut context = Context::pure();
    let token = crate::CancelToken::new();
    context.set_cancel_token(Some(token.clone()));
    let render = |context: &Context, output_bytes| {
        context.render_template_limited(&template, &whole, None, 1 << 20, output_bytes)
    };
    assert_eq!(render(&context, 64), Ok(Some("a\nb\nc".to_owned())));
    assert_eq!(render(&context, 2), Ok(None));
    assert!(
        context
            .template_body(&template, &mut fields, None)
            .is_some()
    );
    token.cancel();
    assert_eq!(render(&context, 64), Err(Error::Cancelled));
    assert!(
        context
            .template_body(&template, &mut fields, None)
            .is_none()
    );
}

#[test]
fn the_layout_stop_follows_the_cancel_token() {
    use weavon_layout::{Parts, literal, space};
    let mut context = Context::pure();
    assert!(context.layout_stop().is_none());
    let token = crate::CancelToken::new();
    context.set_cancel_token(Some(token.clone()));
    let stop = || context.layout_stop().expect("a token gives a stop");
    assert!(!stop().step());
    let template =
        weavon_templates::Template::compile("t", "<$body$>", 16, &mut |_| Err::<String, ()>(()))
            .expect("the template compiles");
    let mut fields = weavon_templates::Context::new();
    let mut body = context
        .template_body(&template, &mut fields, Some(40))
        .expect("the template has one body");
    body.push(literal("before"));
    token.cancel();
    assert!(stop().step());
    for i in 0..4_000 {
        body.push(literal(format!("w{i}")) + space());
    }
    assert_eq!(context.finish_template_body(body), Err(Error::Cancelled));
}

#[test]
fn a_large_body_renders_as_in_one_piece() {
    use weavon_layout::{Doc, Parts, blankline, cr, literal, space};
    let compile = |source: &str| {
        weavon_templates::Template::compile("t", source, 16, &mut |_| Err::<String, ()>(()))
            .expect("the template compiles")
    };
    let paragraph = |i: usize| literal("word") + space() + literal(i.to_string()) + blankline();
    let bodies = [
        (0..40_000).map(paragraph).sum::<Doc>(),
        (0..40_000).map(paragraph).sum::<Doc>() + literal("end") + cr(),
        (0..200_000).map(|_| cr()).sum::<Doc>(),
    ];
    let templates = [
        ("$body$", true),
        ("a\n\n$body$\nb\n", true),
        ("<$body$>", true),
        ("  $body$\nx", false),
        (
            "$if(body)$yes$endif$\n$body$\n$for(list)$  $it$\n$endfor$",
            true,
        ),
        ("$body$\n$body$", false),
        ("$body$ $^$x\ny", false),
        ("$body/uppercase$", false),
    ];
    let context = Context::pure();
    for (source, streams) in templates {
        let template = compile(source);
        for body in &bodies {
            for width in [None, Some(20)] {
                let mut fields = weavon_templates::Context::new();
                fields.insert("list", weavon_templates::Val::List(vec!["i".into()]));
                let mut whole = fields.clone();
                whole.insert("body", body.clone());
                let expected = template
                    .render_limited_width(&whole, width, usize::MAX, usize::MAX, None)
                    .expect("the template renders");
                let borrowed = context.render_template(&template, &whole, width);
                assert_eq!(
                    borrowed.ok().as_ref(),
                    Some(&expected),
                    "{source:?} borrowed"
                );
                let streamed = context.render_template_owned(&template, whole, width);
                assert_eq!(streamed.ok().as_ref(), Some(&expected), "{source:?}");
                let parts = context.template_body(&template, &mut fields, width);
                assert_eq!(parts.is_some(), streams, "{source:?}");
                if let Some(mut out) = parts {
                    out.push_items(body.clone());
                    let text = context.finish_template_body(out).expect("the body fits");
                    assert_eq!(text.as_ref(), Some(&expected), "{source:?} in parts");
                }
                let tape = weavon_layout::doc_to_tape(body).expect("each node has an event");
                let text = context.render_template_body(&template, fields, tape, width);
                assert_eq!(text.ok().as_ref(), Some(&expected), "{source:?} as a tape");
            }
        }
    }
}

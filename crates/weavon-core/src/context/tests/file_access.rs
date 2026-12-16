use super::*;

const UNSAFE_MEDIA_PATHS: [&str; 16] = [
    "C:evil.png",
    "sub/C:evil.png",
    "a.png:$DATA",
    "CON",
    "NUL.png",
    "sub/aux.txt",
    "com9.png",
    "LPT1",
    "a\u{1}b.png",
    "a\u{7f}b.png",
    "sub\nname/a.png",
    "trailing.",
    "trailing ",
    "dir./a.png",
    "a\\b.png",
    "/abs.png",
];

#[test]
fn media_segments_that_windows_resolves_elsewhere_are_unsafe() {
    for path in UNSAFE_MEDIA_PATHS {
        let error = files::validate_relative_media_path(path).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{path:?}");
    }
    for segment in [
        "console.png",
        "com10",
        "lpt0.txt",
        "nul_",
        "a b.png",
        ".hidden",
    ] {
        assert!(is_safe_media_segment(segment), "{segment:?}");
    }
    assert_eq!(
        files::validate_relative_media_path("media/sub/a.png").unwrap(),
        ("a.png", vec!["media", "sub"])
    );
}

#[test]
fn media_extraction_refuses_unsafe_paths_and_writes_nothing() {
    let dir = scratch("unsafe-media");
    for path in UNSAFE_MEDIA_PATHS {
        let error = write_real_media_file(&dir, path, b"x").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{path:?}");
    }
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    write_real_media_file(&format!("{dir}//"), "media/a.png", b"x").unwrap();
    assert_eq!(std::fs::read(format!("{dir}/media/a.png")).unwrap(), b"x");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn media_root_keeps_a_root_and_rejects_an_empty_folder() {
    assert_eq!(files::media_root("/").unwrap(), "/");
    assert_eq!(files::media_root("///").unwrap(), "/");
    assert_eq!(files::media_root("out//").unwrap(), "out");
    assert_eq!(files::media_root("out/./.").unwrap(), "out");
    assert_eq!(files::media_root("./").unwrap(), ".");
    assert_eq!(files::media_root("C:").unwrap(), "C:");
    #[cfg(windows)]
    {
        assert_eq!(files::media_root("C:/").unwrap(), "C:/");
        assert_eq!(files::media_root("C:\\").unwrap(), "C:\\");
        assert_eq!(files::media_root("out\\").unwrap(), "out");
    }
    #[cfg(not(windows))]
    {
        assert_eq!(files::media_root("C:/").unwrap(), "C:");
        assert_eq!(files::media_root("out\\").unwrap(), "out\\");
    }
    for root in ["", "/", "out"] {
        let result = write_real_media_file(root, "../a.png", b"x");
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }
    let error = write_real_media_file("", "a.png", b"x").unwrap_err();
    assert_eq!(error.to_string(), "empty media extraction directory");
}

#[cfg(unix)]
#[test]
fn media_extraction_refuses_a_linked_root_that_ends_in_a_separator_or_a_dot() {
    let folder = scratch("media-root-link");
    let target = format!("{folder}/target");
    std::fs::create_dir(&target).unwrap();
    std::os::unix::fs::symlink(&target, format!("{folder}/evil:")).unwrap();
    std::os::unix::fs::symlink(&target, format!("{folder}/link")).unwrap();
    let followed: Vec<_> = ["evil:/", "evil://", "evil:/.", "link/.", "link/./"]
        .into_iter()
        .filter(|root| write_real_media_file(&format!("{folder}/{root}"), "a.png", b"x").is_ok())
        .collect();
    assert_eq!(followed, Vec::<&str>::new());
    assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn default_media_write_rejects_an_empty_root_and_unsafe_paths() {
    let mut host = PureHost::default();
    let error = host.write_media_file("", "a.png", b"x").unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    for path in UNSAFE_MEDIA_PATHS {
        let error = host.write_media_file("out", path, b"x").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{path:?}");
    }
    assert!(host.files.is_empty());
    host.write_media_file("/", "m/a.png", b"1").unwrap();
    host.write_media_file("out/", "b.png", b"2").unwrap();
    host.write_media_file("C:/", "c.png", b"3").unwrap();
    assert_eq!(
        host.files.keys().collect::<Vec<_>>(),
        ["/m/a.png", "C:/c.png", "out/b.png"]
    );
}

#[test]
fn a_copy_to_a_path_without_a_file_name_fails_before_any_write() {
    let folder = scratch("copy-root");
    let source = format!("{folder}/a.txt");
    std::fs::write(&source, "text").unwrap();
    let mut host = NativeHost;
    for to in ["/", "..", &format!("{folder}/.."), ""] {
        let error = host.copy_file(&source, to).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{to:?}");
    }
    let leftovers = std::fs::read_dir(".")
        .unwrap()
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(".copyFile"))
        .count();
    assert_eq!(leftovers, 0);
    std::fs::remove_dir_all(&folder).unwrap();
}

#[cfg(unix)]
#[test]
fn a_failed_copy_of_a_read_only_file_removes_its_temporary_file() {
    use std::os::unix::fs::PermissionsExt;

    let folder = scratch("copy-read-only");
    let source = format!("{folder}/a.txt");
    std::fs::write(&source, "text").unwrap();
    std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o444)).unwrap();
    let target = format!("{folder}/target");
    std::fs::create_dir(&target).unwrap();
    std::fs::write(format!("{target}/keep"), "").unwrap();
    let mut host = NativeHost;

    assert!(host.copy_file(&source, &target).is_err());
    let names: Vec<_> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with("._"))
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");

    let copy = format!("{folder}/b.txt");
    host.copy_file(&source, &copy).unwrap();
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "text");
    let mode = std::fs::metadata(&copy).unwrap().permissions().mode();
    if std::fs::metadata(&source).unwrap().permissions().mode() & 0o777 == 0o444 {
        assert_eq!(mode & 0o777, 0o444);
    }
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn pure_host_is_not_in_sandbox_mode_unless_asked() {
    assert!(!PureHost::default().is_sandboxed());
    assert!(!Context::pure().host().is_sandboxed());
    assert!(!Context::pure().is_sandboxed());
    assert!(Context::new(Box::new(PureHost::sandboxed())).is_sandboxed());
    assert!(PureHost::sandboxed().is_sandboxed());
    assert!(!PureHost::sandboxed().with_sandboxed(false).is_sandboxed());
    assert!(PureHost::default().with_sandboxed(true).is_sandboxed());
}

#[test]
fn pure_host_keeps_absolute_and_relative_trees_apart() {
    let mut host = PureHost::default();
    for path in ["/a/b.txt", "/c.txt", "d.txt", "e/f.txt"] {
        host.files.insert(path.into(), Vec::new());
    }
    assert_eq!(host.list_directory("/").unwrap(), ["a", "c.txt"]);
    assert_eq!(host.list_directory("//").unwrap(), ["a", "c.txt"]);
    assert_eq!(host.list_directory("/a").unwrap(), ["b.txt"]);
    assert_eq!(host.list_directory(".").unwrap(), ["d.txt", "e"]);
    assert_eq!(host.list_directory("").unwrap(), ["d.txt", "e"]);
    for path in ["/", ".", "/a", "e"] {
        assert_eq!(host.path_kind(path, true).unwrap(), PathKind::Directory);
    }

    let mut relative = PureHost::default();
    relative.files.insert("d.txt".into(), Vec::new());
    assert_eq!(relative.path_kind("/", true).unwrap(), PathKind::Missing);
    let error = relative.list_directory("/").unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);

    let mut absolute = PureHost::default();
    absolute.files.insert("/a.txt".into(), Vec::new());
    assert_eq!(absolute.path_kind(".", true).unwrap(), PathKind::Missing);
    let error = absolute.list_directory(".").unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
}

#[test]
fn pure_host_limited_read_checks_the_size_and_the_path() {
    let mut host = PureHost::default();
    host.files.insert("a".into(), b"data".to_vec());
    assert_eq!(host.read_file_limited("a", 4).unwrap(), b"data");
    let error = host.read_file_limited("a", 3).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::FileTooLarge);
    let error = host.read_file_limited("b", 3).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert_eq!(error.to_string(), "b: does not exist");
}

#[test]
fn temporary_directory_template_must_be_a_plain_file_name() {
    let dir = scratch("temp-template");
    let mut host = NativeHost;
    for template in [
        "../escape",
        "a/b",
        "a\\b",
        "C:x",
        "",
        ".",
        "..",
        "a\0b",
        "a\nb",
    ] {
        let error = host.create_temporary_directory(&dir, template).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{template:?}");
    }
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    let parent_entries = |dir: &str| {
        std::fs::read_dir(Path::new(dir).parent().unwrap())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().starts_with("escape-"))
            .count()
    };
    assert_eq!(parent_entries(&dir), 0);

    let made = host.create_temporary_directory(&dir, "tpl").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&made).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }
    assert_eq!(Path::new(&made).parent(), Some(Path::new(&dir)));
    std::fs::remove_dir_all(&dir).unwrap();
}

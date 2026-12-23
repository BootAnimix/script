use bootanimix_core::encode_solid_png;
use std::process::Command;

fn cli_bin() -> &'static str {
    env!("CARGO_BIN_EXE_bootanimix")
}

#[test]
fn cli_end_to_end_import_info_build_inspect_validate_preview_and_magisk() {
    let dir = tempfile::tempdir().unwrap();
    let frames_dir = dir.path().join("frames");
    std::fs::create_dir_all(&frames_dir).unwrap();

    let png0 = encode_solid_png(64, 64, [255, 64, 64, 255]).unwrap();
    let png1 = encode_solid_png(64, 64, [64, 255, 64, 255]).unwrap();
    std::fs::write(frames_dir.join("0000.png"), &png0).unwrap();
    std::fs::write(frames_dir.join("0001.png"), &png1).unwrap();

    // 1. doctor
    let doc_out = Command::new(cli_bin())
        .args(["--json", "doctor"])
        .output()
        .unwrap();
    assert!(doc_out.status.success());

    // 2. import
    let proj_dir = dir.path().join("proj");
    let imp_out = Command::new(cli_bin())
        .args([
            "--json",
            "import",
            frames_dir.to_str().unwrap(),
            "--output",
            proj_dir.to_str().unwrap(),
            "--fps",
            "30",
        ])
        .output()
        .unwrap();
    assert!(imp_out.status.success());

    // 3. info
    let info_out = Command::new(cli_bin())
        .args(["--json", "info", proj_dir.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(info_out.status.success());

    // 4. build
    let built_zip = dir.path().join("bootanimation.zip");
    let build_out = Command::new(cli_bin())
        .args([
            "--json",
            "build",
            proj_dir.to_str().unwrap(),
            "--output",
            built_zip.to_str().unwrap(),
            "--optimize-png",
        ])
        .output()
        .unwrap();
    assert!(build_out.status.success());
    assert!(built_zip.exists());

    // 5. inspect
    let insp_out = Command::new(cli_bin())
        .args(["--json", "inspect", built_zip.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(insp_out.status.success());
    let insp_json: serde_json::Value = serde_json::from_slice(&insp_out.stdout).unwrap();
    assert_eq!(insp_json["has_desc_txt"], true);
    assert_eq!(insp_json["compressed_entries"].as_array().unwrap().len(), 0);

    // 6. validate (valid archive returns exit code 0)
    let val_out = Command::new(cli_bin())
        .args(["--json", "validate", built_zip.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(val_out.status.success());

    // 7. preview schedule
    let prev_out = Command::new(cli_bin())
        .args([
            "--json",
            "preview",
            proj_dir.to_str().unwrap(),
            "--max-ticks",
            "20",
        ])
        .output()
        .unwrap();
    assert!(prev_out.status.success());

    // 8. export magisk
    let magisk_zip = dir.path().join("magisk_boot.zip");
    let magisk_out = Command::new(cli_bin())
        .args([
            "--json",
            "export",
            "magisk",
            proj_dir.to_str().unwrap(),
            "--output",
            magisk_zip.to_str().unwrap(),
            "--id",
            "bootanimix_test_mod",
        ])
        .output()
        .unwrap();
    assert!(magisk_out.status.success());
    assert!(magisk_zip.exists());
}

#[test]
fn cli_returns_nonzero_on_invalid_input_and_missing_paths() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("does_not_exist.zip");
    let out = Command::new(cli_bin())
        .args(["inspect", missing.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!out.status.success());
}

fn run(args: &[&std::ffi::OsStr]) -> std::process::Output {
    Command::new(cli_bin()).args(args).output().unwrap()
}

#[test]
fn import_protects_existing_projects_unless_forced() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("sample");
    let sample = |extra: &[&str]| {
        let mut args = vec!["sample".as_ref(), project.as_os_str()];
        args.extend(extra.iter().map(AsRef::<std::ffi::OsStr>::as_ref));
        run(&args)
    };
    assert!(sample(&[]).status.success());
    let second = sample(&[]);
    assert_eq!(second.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&second.stderr).contains("--force"));
    assert!(sample(&["--force"]).status.success());

    // Video-only options are rejected instead of being silently ignored.
    let zip = dir.path().join("boot.zip");
    let built = run(&[
        "build".as_ref(),
        project.as_os_str(),
        "--output".as_ref(),
        zip.as_os_str(),
    ]);
    assert!(built.status.success());
    let import = run(&[
        "import".as_ref(),
        zip.as_os_str(),
        "--output".as_ref(),
        dir.path().join("again").as_os_str(),
        "--start".as_ref(),
        "1".as_ref(),
    ]);
    assert_eq!(import.status.code(), Some(1));
    assert!(!dir.path().join("again").exists());
}

#[test]
fn samsung_animations_go_out_and_come_back() {
    let dir = tempfile::tempdir().unwrap();
    let text = |name: &str| dir.path().join(name).display().to_string();
    let bootanimix = |line: &[&str]| {
        let out = Command::new(cli_bin()).args(line).output().unwrap();
        let printed = String::from_utf8_lossy(&out.stdout).into_owned();
        let complaint = String::from_utf8_lossy(&out.stderr).into_owned();
        (out.status.code(), printed, complaint)
    };
    let (project, module, files) = (text("project"), text("module.zip"), text("files"));
    bootanimix(&["sample", &project]);

    let (code, printed, complaint) = bootanimix(&[
        "export", "samsung", &project, "-o", &module, "--fps", "15", "--resize", "90x200", "--id",
        "my_phone",
    ]);
    assert_eq!(code, Some(0), "{complaint}");
    assert!(printed.contains("90x200 @ 15 FPS"), "{printed}");
    assert!(printed.contains("Left out: 'part2'"), "{printed}");
    let (_, printed, _) = bootanimix(&["inspect", &module]);
    assert!(
        printed.contains("system/media/bootsamsungloop.qmg"),
        "{printed}"
    );
    assert!(!printed.contains("WARNING"), "{printed}");
    let (code, printed, _) = bootanimix(&["validate", &module]);
    assert_eq!(code, Some(0), "{printed}");
    assert!(printed.contains("Outcome: valid\n"), "{printed}");

    let (code, printed, complaint) =
        bootanimix(&["--json", "import", &module, "-o", &text("imported")]);
    assert_eq!(code, Some(0), "{complaint}");
    let manifest: serde_json::Value = serde_json::from_str(&printed).unwrap();
    assert_eq!(manifest["descriptor"]["fps"], 15);
    assert_eq!(manifest["descriptor"]["width"], 90);
    assert_eq!(manifest["magisk"]["module_id"], "my_phone");

    let export = |extra: &[&str]| {
        let line = ["export", "samsung", &project, "-o", &files, "--files-only"];
        bootanimix(&[&line[..], extra].concat())
    };
    assert_eq!(export(&[]).0, Some(0));
    let (code, _, complaint) = export(&[]);
    assert_eq!(code, Some(1), "existing files are kept");
    assert!(complaint.contains("--force"), "{complaint}");
    assert_eq!(export(&["--force", "--no-smoothing"]).0, Some(0));

    let intro = format!("{files}/bootsamsung.qmg");
    let (_, printed, _) = bootanimix(&["--json", "inspect", &intro]);
    let info: serde_json::Value = serde_json::from_str(&printed).unwrap();
    assert_eq!(
        (&info["width"], &info["frame_count"]),
        (&360.into(), &10.into())
    );
    let (code, printed, _) = bootanimix(&["preview", &intro]);
    assert_eq!(code, Some(0));
    assert!(printed.contains("360x780 @ 12 FPS"), "{printed}");

    let whole = std::fs::read(&intro).unwrap();
    std::fs::write(&intro, &whole[..whole.len() - 9]).unwrap();
    let (code, printed, _) = bootanimix(&["validate", &intro]);
    assert_eq!(code, Some(2));
    assert!(printed.contains("BA-QMG-001"), "{printed}");
}

#[test]
fn a_module_is_judged_by_the_animation_in_it() {
    let dir = tempfile::tempdir().unwrap();
    let (project, module) = (dir.path().join("p"), dir.path().join("module.zip"));
    run(&["sample".as_ref(), project.as_os_str()]);
    run(&[
        "export".as_ref(),
        "magisk".as_ref(),
        project.as_os_str(),
        "-o".as_ref(),
        module.as_os_str(),
    ]);

    let validated = run(&["validate".as_ref(), module.as_os_str()]);
    assert_eq!(validated.status.code(), Some(0));
    let inspected = run(&["inspect".as_ref(), module.as_os_str()]);
    let printed = String::from_utf8_lossy(&inspected.stdout).into_owned();
    assert!(printed.contains("/bootanimation.zip"), "{printed}");
    assert!(printed.contains("360x780 @ 30 FPS"), "{printed}");
    assert!(!printed.contains("WARNING"), "{printed}");
}

#[test]
fn validate_exit_code_distinguishes_invalid_from_failed() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("p");
    run(&["sample".as_ref(), project.as_os_str()]);
    let validate = || {
        run(&["validate".as_ref(), project.as_os_str()])
            .status
            .code()
    };
    assert_eq!(validate(), Some(0));
    std::fs::remove_file(project.join("assets/part0/00000.png")).unwrap();
    assert_eq!(validate(), Some(2));
    std::fs::remove_file(project.join("project.bootanimix.json")).unwrap();
    assert_eq!(validate(), Some(1));
}

#[test]
fn closed_stdout_does_not_panic() {
    use std::process::Stdio;
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("p");
    run(&["sample".as_ref(), project.as_os_str()]);
    let mut child = Command::new(cli_bin())
        .args(["--json".as_ref(), "preview".as_ref(), project.as_os_str()])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
}

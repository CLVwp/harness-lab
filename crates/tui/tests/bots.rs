use harness::workspace::Workspace;
use std::process::Command;

#[test]
fn scheduled_and_custom_bots_work_without_a_terminal() {
    let dir = std::env::temp_dir().join(format!("harness-headless-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let root = dir.canonicalize().unwrap();
    let file = root.join("workspace.json");
    let mut ws = Workspace::default();
    for (cmd, args) in [
        ("/workflow", "set revue Lire |> Résumer {{last}}"),
        ("/hook", "set trace workflow:revue save rapport"),
        ("/bot", "set horloge revue cron * * * * *"),
        ("/bot", "set livraison revue on action:release"),
    ] {
        ws.update(&file, &root, cmd, args).unwrap();
    }
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_harness"))
            .current_dir(&root)
            .env("HARNESS_HOME", &root)
            .env("HARNESS_SESSION_DIR", root.join("sessions"))
            .env_remove("HARNESS_SESSION")
            .env_remove("HARNESS_CONTEXT_BUDGET")
            .env_remove("HARNESS_RESERVE_OUTPUT")
            .args(["--provider", "mock"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{:?}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let timed = run(&["--tick"]);
    assert!(timed.contains("horloge") && !timed.contains("livraison"));
    let event = run(&["--emit", "release"]);
    assert!(event.contains("livraison") && !event.contains("horloge"));
    assert_eq!(
        Workspace::load(&file).unwrap().artifact(&root, "rapport"),
        Some("(mock) provider pret.")
    );
    let saved = harness::SessionStore::inspect(&root.join("sessions"));
    assert_eq!(saved.len(), 2);
    assert!(saved.iter().all(|s| s.messages == 4));
    std::fs::remove_dir_all(root).unwrap();
}

use super::*;
use crate::testing::{Tools, count};

const RUNTIME: &str = "ios1";

async fn setup() -> (Tools, Saved) {
    let mut tools = Tools::new();
    tools.simulator();
    tools.env.set("WHIT_STORIES_IOS_CACHE", tools.path(""));
    let saved = Saved::open(&tools.env).await.unwrap();
    (tools, saved)
}

fn record(tools: &Tools) -> Option<Identity> {
    serde_json::from_str(&tools.read("whit-stories-ios/seed.json")).ok()
}

fn edit(tools: &Tools, from: &str, to: &str) {
    let devices = tools.read("devices");
    assert!(devices.contains(from), "{devices}");
    tools.write("devices", devices.replace(from, to));
}

#[tokio::test]
async fn a_saved_phone_is_reused_until_its_runtime_changes() {
    let (tools, saved) = setup().await;
    let first = saved
        .select(&tools.env, Some(RUNTIME))
        .await
        .unwrap()
        .unwrap();
    let again = saved
        .select(&tools.env, Some(RUNTIME))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.identity, again.identity);
    let calls = tools.calls();
    assert_eq!((count(&calls, "create"), count(&calls, "delete")), (1, 0));

    saved.select(&tools.env, Some("ios2")).await.unwrap();
    let calls = tools.calls();
    assert_eq!((count(&calls, "create"), count(&calls, "delete")), (1, 1));
    assert_eq!(record(&tools).unwrap().runtime, "ios2");
    assert_eq!(tools.read("devices").lines().count(), 1);

    // Cleaning again has nothing left to delete.
    for deletions in [1, 0] {
        saved.clean(&tools.env).await.unwrap();
        assert_eq!(count(&tools.calls(), "delete"), deletions);
        assert!(record(&tools).is_none() && tools.read("devices").is_empty());
    }
}

#[tokio::test]
async fn never_touches_a_running_or_different_phone() {
    for (from, to) in [
        ("Shutdown", "Booted"),
        ("|Whit Stories ", "|My iPhone "),
        ("iPhone-17", "iPhone-18"),
        ("ios1|", "ios2|"),
    ] {
        let (tools, saved) = setup().await;
        saved.select(&tools.env, Some(RUNTIME)).await.unwrap();
        edit(&tools, from, to);
        tools.calls();
        for runtime in [None, Some(RUNTIME)] {
            assert!(saved.select(&tools.env, runtime).await.is_err(), "{to}");
        }
        assert!(tools.calls().iter().all(|call| call == "list"));
        assert!(record(&tools).is_some());
        assert_eq!(tools.read("devices").lines().count(), 1);
    }
}

#[tokio::test]
async fn a_missing_phone_is_recreated_without_adopting_another() {
    let (tools, saved) = setup().await;
    saved.select(&tools.env, Some(RUNTIME)).await.unwrap();
    edit(&tools, "|00000001-", "|0000000F-");
    let phone = saved
        .select(&tools.env, Some(RUNTIME))
        .await
        .unwrap()
        .unwrap();
    assert!(phone.udid().unwrap().starts_with("00000002-"));
    assert_eq!(count(&tools.calls(), "delete"), 0);
}

#[tokio::test]
async fn a_lost_reply_to_create_is_recovered_only_for_deletion() {
    // The saved phone is found later, even if the service was down at first.
    let (tools, saved) = setup().await;
    tools.write("plan", "lose create\nfail list\nfail list\nfail list\n");
    assert!(saved.select(&tools.env, Some(RUNTIME)).await.is_err());
    assert!(record(&tools).unwrap().udid.is_none());
    assert_eq!(count(&tools.calls(), "create"), 1);
    saved.select(&tools.env, None).await.unwrap();
    assert!(record(&tools).is_none() && tools.read("devices").is_empty());

    // Nobody could find a temporary phone later. Delete it at once.
    tools.write(
        "devices",
        "ios1|FFFFFFFF-753E-4F97-A54F-8AE9F755E4DA|Mine|Booted|iPhone\n",
    );
    tools.write("plan", "lose create\n");
    let other = tools.read("devices");
    tools.calls();
    let error = Phone::create(&tools.env, Owner::Temporary, RUNTIME, None)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("create failed"), "{error}");
    let calls = tools.calls();
    assert_eq!((count(&calls, "create"), count(&calls, "delete")), (1, 1));
    assert_eq!(tools.read("devices"), other);
}

#[tokio::test]
async fn deletion_confirms_lost_replies_before_going_on() {
    let (tools, _saved) = setup().await;
    let mut phone = Phone::create(&tools.env, Owner::Temporary, RUNTIME, None)
        .await
        .unwrap();
    edit(&tools, "Shutdown", "Booted");
    tools.write("plan", "fail shutdown\n");
    tools.calls();
    assert!(phone.delete(&tools.env).await.is_err());
    assert_eq!(count(&tools.calls(), "delete"), 0);

    tools.write("plan", "lose shutdown\nlose delete\n");
    phone.delete(&tools.env).await.unwrap();
    assert!(tools.read("devices").is_empty());

    // A failed deletion never counts as one.
    let mut phone = Phone::create(&tools.env, Owner::Temporary, RUNTIME, None)
        .await
        .unwrap();
    tools.write("plan", "fail delete\n");
    assert!(
        phone
            .delete(&tools.env)
            .await
            .unwrap_err()
            .to_string()
            .contains("still present")
    );
}

#[tokio::test]
async fn an_unavailable_inventory_is_asked_again_but_never_assumed() {
    let (tools, _saved) = setup().await;
    let mut phone = Phone::create(&tools.env, Owner::Temporary, RUNTIME, None)
        .await
        .unwrap();
    tools.write("plan", "fail list\nfail list\n");
    phone.expect(&tools.env, "Shutdown").await.unwrap();
    tools.write("plan", "fail list\nfail list\nfail list\n");
    tools.calls();
    assert!(phone.delete(&tools.env).await.is_err());
    assert_eq!(tools.calls(), ["list"; 3]);
}

#[tokio::test]
async fn one_session_holds_the_phone_and_clean_leaves_other_files_alone() {
    let (tools, saved) = setup().await;
    saved.select(&tools.env, Some(RUNTIME)).await.unwrap();
    let error = Saved::open(&tools.env).await.err().unwrap();
    assert!(error.to_string().contains("in use"));
    for name in ["fixture.json", "lock", "host-1"] {
        tools.write(name, "unrelated");
    }
    tools.write("whit-stories-ios/host-1", "");
    saved.clean(&tools.env).await.unwrap();
    for name in ["fixture.json", "lock", "host-1"] {
        assert_eq!(tools.read(name), "unrelated");
    }
    assert!(!tools.path("whit-stories-ios/host-1").exists());
    drop(saved);
    Saved::open(&tools.env).await.unwrap();
}

#[test]
fn a_replaced_container_is_not_the_installed_app() {
    let tools = Tools::new();
    tools.write("Documents/session.txt", "");
    tools.write("Documents/kept", "");
    let docs = tools.path("Documents");
    let container = Container::read("A", &docs).unwrap();
    container.unchanged("A").unwrap();
    assert!(container.unchanged("B").is_err());
    clear_session(&docs).unwrap();
    assert!(!docs.join("session.txt").exists() && docs.join("kept").exists());
    fs::rename(&docs, tools.path("old")).unwrap();
    fs::create_dir(&docs).unwrap();
    assert!(container.unchanged("A").is_err());
    assert!(Container::read("A", &tools.path("old")).is_err());
}

#[tokio::test]
async fn a_manifest_is_handed_over_once_and_only_for_the_same_inputs() {
    let (tools, saved) = setup().await;
    tools.write("Documents/kept", "");
    let container = Container::read("A", &tools.path("Documents")).unwrap();
    let manifest = Manifest {
        inputs: "1".into(),
        container,
        app: "2".into(),
    };
    for (inputs, expected) in [("1", Some(&manifest)), ("2", None)] {
        saved.keep_manifest(&manifest).unwrap();
        assert_eq!(saved.take_manifest(inputs).unwrap().as_ref(), expected);
        assert_eq!(saved.take_manifest("1").unwrap(), None);
    }
}

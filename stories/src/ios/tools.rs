//! Read-only questions for Xcode and the Simulator service.
use crate::{
    doctor::Report,
    process::{Env, capture},
};
use serde::{Deserialize, de::DeserializeOwned};
use std::{collections::BTreeMap, time::Duration};

pub const MODEL: &str = "com.apple.CoreSimulator.SimDeviceType.iPhone-17";

#[derive(Clone, Debug, Deserialize)]
pub struct Runtime {
    identifier: String,
    #[serde(default, rename = "isAvailable")]
    available: bool,
}

#[derive(Debug, Deserialize)]
struct DeviceType {
    identifier: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Device {
    pub udid: String,
    pub name: String,
    pub state: String,
    #[serde(rename = "deviceTypeIdentifier")]
    pub model: Option<String>,
}

pub type Devices = BTreeMap<String, Vec<Device>>;

/// The newest available iOS that supports iPhone 17, if any.
pub fn newest(runtimes: &[Runtime]) -> Option<&str> {
    let version = |runtime: &Runtime| {
        let version = runtime
            .identifier
            .strip_prefix("com.apple.CoreSimulator.SimRuntime.iOS-")?;
        // Compare the components as numbers: 27.10 follows 27.2.
        let parts: Option<Vec<u32>> = version.split('-').map(|part| part.parse().ok()).collect();
        parts.filter(|parts| runtime.available && parts[0] >= 26)
    };
    runtimes
        .iter()
        .filter_map(|runtime| Some((version(runtime)?, &*runtime.identifier)))
        .max()
        .map(|(_, identifier)| identifier)
}

/// One simctl listing. None means that the service gave no usable answer.
pub async fn listing<T: DeserializeOwned>(env: &Env, kind: &str) -> Option<T> {
    // The first simctl call after upgrading Xcode may start a new service.
    let limit = Duration::from_secs(if kind == "runtimes" { 60 } else { 15 });
    let mut command = env.command("xcrun");
    command.args(["simctl", "list", kind, "--json"]);
    match capture(command, limit).await {
        Ok(output) => {
            let mut lists: BTreeMap<String, serde_json::Value> =
                serde_json::from_str(&output.stdout).ok()?;
            serde_json::from_value(lists.remove(kind)?).ok()
        }
        Err(error) => {
            eprintln!("simctl list {kind}: {error}");
            None
        }
    }
}

/// Ask twice at most. A valid empty list is an answer, even when the target
/// we need is missing from it.
async fn targets<T: DeserializeOwned>(env: &Env, kind: &str) -> Option<Vec<T>> {
    if let Some(items) = listing(env, kind).await {
        return Some(items);
    }
    eprintln!("Retrying simctl list {kind}");
    listing(env, kind).await
}

pub async fn runtimes(env: &Env) -> Option<Vec<Runtime>> {
    targets(env, "runtimes").await
}

pub async fn check(env: &Env, report: &mut Report) {
    let xcode = env.probe("xcodebuild", &["-version"]).await;
    let xcode = xcode.as_deref().and_then(|text| text.lines().next());
    report.check(
        xcode.is_some(),
        xcode.unwrap_or("Xcode"),
        "Install Xcode and select it with DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer",
    );
    report.check(
        env.which("codesign").is_some(),
        "codesign",
        "Install the macOS command-line tools with xcode-select --install",
    );
    if xcode.is_none() {
        return;
    }
    for tool in ["clang", "swiftc"] {
        let found = env.probe("xcrun", &["--find", tool]).await;
        report.check(found.is_some(), tool, format!("Check xcrun --find {tool}"));
    }
    for sdk in ["macosx", "iphonesimulator"] {
        let version = env
            .probe("xcrun", &["--sdk", sdk, "--show-sdk-version"])
            .await;
        report.check(
            version.is_some(),
            format!("{sdk} SDK {}", version.as_deref().unwrap_or_default()).trim_end(),
            "Install the SDK in Xcode Settings → Components",
        );
    }
    let runtimes = runtimes(env).await;
    let types: Option<Vec<DeviceType>> = match runtimes {
        Some(_) => targets(env, "devicetypes").await,
        None => None,
    };
    report.check(
        types.is_some(),
        "CoreSimulator",
        "Check xcrun simctl list and finish Xcode first launch",
    );
    let (Some(runtimes), Some(types)) = (runtimes, types) else {
        return;
    };
    let version = newest(&runtimes)
        .and_then(|identifier| identifier.rsplit_once("iOS-"))
        .map(|(_, version)| version.replace('-', "."));
    report.check(
        version.is_some(),
        format!("iOS runtime {}", version.as_deref().unwrap_or_default()).trim_end(),
        "Install an iOS 26 or newer Simulator runtime in Xcode Settings → Components",
    );
    report.check(
        types.iter().any(|item| item.identifier == MODEL),
        "iPhone 17",
        "Select an Xcode installation with the iPhone 17 device type",
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Tools;

    const XCRUN: &str = r#"
echo "$*" >> "$TEST/calls"
case "$*" in
    "--find "*) echo "/path/$2" ;;
    *--show-sdk-version) echo 27.2 ;;
    "simctl list runtimes --json") cat "$TEST/runtimes" ;;
    "simctl list devicetypes --json") cat "$TEST/devicetypes" ;;
    *) exit 1 ;;
esac"#;

    #[tokio::test]
    async fn checks_the_selected_xcode_and_newest_available_ios() {
        let tools = Tools::new();
        tools.script(
            "xcodebuild",
            "echo 'Xcode 27.3'; echo 'Build version 27C47'",
        );
        tools.script("codesign", "");
        tools.script("xcrun", XCRUN);
        let runtimes: Vec<_> = ["iOS-18-1", "iOS-27-10", "iOS-27-2", "tvOS-28-0", "iOS-28-0"]
            .iter()
            .map(|version| {
                serde_json::json!({
                    "identifier": format!("com.apple.CoreSimulator.SimRuntime.{version}"),
                    "isAvailable": *version != "iOS-28-0",
                })
            })
            .collect();
        tools.write(
            "runtimes",
            serde_json::json!({ "runtimes": runtimes }).to_string(),
        );
        tools.write(
            "devicetypes",
            format!(r#"{{"devicetypes":[{{"identifier":"{MODEL}"}}]}}"#),
        );
        let results = Report::collect(async |report| check(&tools.env, report).await).await;
        assert!(results.iter().all(|(_, ok)| *ok), "{results:?}");
        for label in ["Xcode 27.3", "iOS runtime 27.10", "iPhone 17"] {
            assert!(results.contains_key(label), "{label}");
        }

        // Valid empty lists are conclusive and are not requested again.
        tools.write("runtimes", r#"{"runtimes":[]}"#);
        tools.write("devicetypes", r#"{"devicetypes":[]}"#);
        tools.write("calls", "");
        let results = Report::collect(async |report| check(&tools.env, report).await).await;
        assert!(!results["iOS runtime"] && !results["iPhone 17"] && results["CoreSimulator"]);
        assert_eq!(tools.read("calls").matches("list").count(), 2);

        // A bad reply is asked for once more and then reported.
        tools.write("runtimes", "bad");
        tools.write("calls", "");
        let results = Report::collect(async |report| check(&tools.env, report).await).await;
        assert!(!results["CoreSimulator"]);
        assert_eq!(tools.read("calls").matches("list").count(), 2);
    }
}

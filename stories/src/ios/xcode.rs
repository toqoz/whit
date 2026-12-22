//! Let Xcode build the Stories app together with your Swift package. Xcode
//! handles its resources, macros and dependencies as in your own app.
use super::INFO;
use crate::{
    process::Env,
    project::{self, Ios},
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Component, Path, PathBuf},
};
use tokio::process::Command;

const HOST: [&str; 3] = ["Fixture.m", "LivePad.h", "Story.swift"];

/// Prepare the project in `dir`. Returns the build command and its product.
pub fn build(
    env: &Env,
    sources: &Path,
    app: &Ios,
    dir: &Path,
    arch: &str,
    flags: &[&str],
) -> Result<(Command, PathBuf)> {
    let project = dir.join("Stories.xcodeproj");
    fs::create_dir_all(&project)?;
    let mut files: Vec<_> = HOST.iter().map(|name| sources.join(name)).collect();
    files.extend(project::files(&app.stories, "swift"));
    let defines: Vec<_> = flags
        .iter()
        .filter_map(|flag| flag.strip_prefix("-D"))
        .collect();
    let text = describe(
        &files,
        &relative(dir, &app.package),
        &app.products,
        &defines,
    )?;
    write(&project.join("project.pbxproj"), &text)?;
    write(&dir.join("Info.plist"), INFO)?;
    let derived = dir.join("DerivedData");
    let mut command = env.command("xcodebuild");
    command
        .args(["-quiet", "-project"])
        .arg(&project)
        .args(["-scheme", "Stories", "-configuration", "Debug"])
        .args([
            "-destination",
            "generic/platform=iOS Simulator",
            "-derivedDataPath",
        ])
        .arg(&derived)
        .arg(format!("ARCHS={arch}"))
        .arg("build")
        .current_dir(dir);
    Ok((
        command,
        derived.join("Build/Products/Debug-iphonesimulator/Stories.app"),
    ))
}

/// Keep the time of an unchanged file, so that Xcode builds only what changed.
fn write(path: &Path, text: &str) -> Result<()> {
    if fs::read_to_string(path).is_ok_and(|current| current == text) {
        return Ok(());
    }
    fs::write(path, text).with_context(|| format!("writing {}", path.display()))
}

/// Xcode finds a local package only relative to the project.
fn relative(from: &Path, to: &Path) -> String {
    let (from, to): (Vec<_>, Vec<_>) = (from.components().collect(), to.components().collect());
    let shared = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let up = from[shared..].iter().map(|_| Component::ParentDir);
    let path: PathBuf = up.chain(to[shared..].iter().copied()).collect();
    path.to_string_lossy().into_owned()
}

fn describe(
    files: &[PathBuf],
    package: &str,
    products: &[String],
    defines: &[&str],
) -> Result<String> {
    let defines = [&["$(inherited)"], defines].concat();
    let mut objects = serde_json::Map::new();
    let mut add = |object: Value| {
        let id = format!("{:024X}", objects.len() + 1);
        objects.insert(id.clone(), object);
        id
    };
    let (mut references, mut compiled) = (vec![], vec![]);
    for file in files {
        let path = file
            .to_str()
            .with_context(|| format!("unexpected path {}", file.display()))?;
        let kind = match path.rsplit('.').next() {
            Some("m") => "sourcecode.c.objc",
            Some("h") => "sourcecode.c.h",
            _ => "sourcecode.swift",
        };
        let reference = add(json!({
            "isa": "PBXFileReference",
            "lastKnownFileType": kind,
            "path": path,
            "sourceTree": "<absolute>",
        }));
        if kind != "sourcecode.c.h" {
            compiled.push(add(json!({ "isa": "PBXBuildFile", "fileRef": reference })));
        }
        references.push(reference);
    }
    let (mut dependencies, mut linked) = (vec![], vec![]);
    for product in products {
        let dependency =
            add(json!({ "isa": "XCSwiftPackageProductDependency", "productName": product }));
        linked.push(add(
            json!({ "isa": "PBXBuildFile", "productRef": dependency }),
        ));
        dependencies.push(dependency);
    }
    let package = add(json!({ "isa": "XCLocalSwiftPackageReference", "relativePath": package }));
    let app = add(json!({
        "isa": "PBXFileReference",
        "explicitFileType": "wrapper.application",
        "includeInIndex": "0",
        "path": "Stories.app",
        "sourceTree": "BUILT_PRODUCTS_DIR",
    }));
    let group = |children: &[String]| json!({ "isa": "PBXGroup", "children": children, "sourceTree": "<group>" });
    let built = add(group(std::slice::from_ref(&app)));
    references.push(built.clone());
    let main = add(group(&references));
    let phase = |isa: &str, files: &[String]| {
        json!({
            "isa": isa,
            "buildActionMask": "2147483647",
            "files": files,
            "runOnlyForDeploymentPostprocessing": "0",
        })
    };
    let phases = [
        add(phase("PBXSourcesBuildPhase", &compiled)),
        add(phase("PBXFrameworksBuildPhase", &linked)),
    ];
    let mut configurations = |settings: Value| {
        let debug = add(json!({
            "isa": "XCBuildConfiguration",
            "name": "Debug",
            "buildSettings": settings,
        }));
        add(json!({
            "isa": "XCConfigurationList",
            "buildConfigurations": [debug],
            "defaultConfigurationIsVisible": "0",
            "defaultConfigurationName": "Debug",
        }))
    };
    let shared = configurations(json!({
        "SDKROOT": "iphoneos",
        // The runtime is never older. Your package can require any version up
        // to this one.
        "IPHONEOS_DEPLOYMENT_TARGET": "26.0",
        "SUPPORTED_PLATFORMS": "iphonesimulator",
        "TARGETED_DEVICE_FAMILY": "1",
        "ONLY_ACTIVE_ARCH": "YES",
    }));
    let own = configurations(json!({
        "PRODUCT_NAME": "Stories",
        "EXECUTABLE_NAME": "Pad",
        "PRODUCT_BUNDLE_IDENTIFIER": super::BUNDLE,
        "INFOPLIST_FILE": "Info.plist",
        "GENERATE_INFOPLIST_FILE": "NO",
        "CODE_SIGN_IDENTITY": "-",
        "CODE_SIGN_STYLE": "Manual",
        "CLANG_ENABLE_OBJC_ARC": "YES",
        "CLANG_ENABLE_MODULES": "YES",
        "SWIFT_VERSION": "5.0",
        "ENABLE_DEBUG_DYLIB": "NO",
        "SWIFT_OPTIMIZATION_LEVEL": "-Onone",
        "GCC_PREPROCESSOR_DEFINITIONS": defines,
        "LD_RUNPATH_SEARCH_PATHS": ["$(inherited)", "@executable_path/Frameworks"],
    }));
    let target = add(json!({
        "isa": "PBXNativeTarget",
        "name": "Stories",
        "productName": "Stories",
        "productType": "com.apple.product-type.application",
        "productReference": app,
        "buildConfigurationList": own,
        "buildPhases": phases,
        "buildRules": [],
        "dependencies": [],
        "packageProductDependencies": dependencies,
    }));
    let root = add(json!({
        "isa": "PBXProject",
        "buildConfigurationList": shared,
        "compatibilityVersion": "Xcode 15.0",
        "developmentRegion": "en",
        "knownRegions": ["en", "Base"],
        "hasScannedForEncodings": "0",
        "mainGroup": main,
        "productRefGroup": built,
        "packageReferences": [package],
        "projectDirPath": "",
        "projectRoot": "",
        "targets": [target],
    }));
    let mut text = String::from("// !$*UTF8*$!\n");
    plist(
        &json!({
            "archiveVersion": "1",
            "classes": {},
            "objectVersion": "60",
            "objects": objects,
            "rootObject": root,
        }),
        &mut text,
    );
    Ok(text + "\n")
}

/// The property list format of project files.
fn plist(value: &Value, out: &mut String) {
    match value {
        Value::Object(fields) => {
            *out += "{\n";
            for (name, value) in fields {
                plist(&json!(name), out);
                *out += " = ";
                plist(value, out);
                *out += ";\n";
            }
            *out += "}";
        }
        Value::Array(items) => {
            *out += "(";
            for item in items {
                plist(item, out);
                *out += ", ";
            }
            *out += ")";
        }
        Value::String(text) => {
            *out += &format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""));
        }
        _ => unreachable!("project files have only text"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_is_found_from_the_project() {
        let from = Path::new("/Users/me/Library/Caches/whit");
        for (to, expected) in [
            ("/Users/me/app/Kit", "../../../app/Kit"),
            ("/Volumes/work/Kit", "../../../../../Volumes/work/Kit"),
            ("/Users/me/Library/Caches/whit/Kit", "Kit"),
        ] {
            assert_eq!(relative(from, Path::new(to)), expected);
        }
    }

    #[test]
    fn every_reference_in_the_project_resolves() {
        let files = ["/a/Fixture.m", "/a/LivePad.h", "/b/My \"own\".swift"].map(PathBuf::from);
        let products = ["Kit".to_owned(), "Icons".to_owned()];
        let text = describe(&files, "../Kit", &products, &["SMOKE"]).unwrap();
        assert!(text.contains(r#""path" = "/b/My \"own\".swift";"#));
        // IDs are the only 24 digit strings. Each has one definition.
        let ids: Vec<_> = text
            .split('"')
            .filter(|part| part.len() == 24 && part.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .collect();
        for id in &ids {
            assert_eq!(text.matches(&format!("\"{id}\" = {{")).count(), 1, "{id}");
        }
        // Everything but the project itself is used by something.
        let defined = text.matches("\"isa\" = ").count();
        let used: std::collections::BTreeSet<_> = ids
            .iter()
            .filter(|id| text.matches(**id).count() > 1)
            .collect();
        assert_eq!(used.len(), defined);
        assert_eq!(
            text.matches("\"PBXBuildFile\"").count(),
            4,
            "headers are not compiled"
        );
        assert!(text.contains("\"$(inherited)\", \"SMOKE\", "));
    }

    /// Without a Simulator. The CI job for both platforms also runs the app.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    #[ignore = "needs Xcode 26 or newer"]
    async fn xcode_builds_the_example_app() {
        use crate::{
            ios::{bundle, follow},
            project::Project,
            report::{Platform, Reporter},
        };
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let project = Project::find(&root.join("../examples/stories"))
            .unwrap()
            .unwrap();
        let app = project.ios.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let log = Reporter::new(Platform::Ios, false, None);
        let mut builds = vec![];
        for _ in 0..2 {
            let (command, product) =
                build(&Env::current(), &root.join("ios"), &app, &dir, "arm64", &[]).unwrap();
            follow(command, &log, 900).await.unwrap();
            for name in [
                "Pad",
                "Info.plist",
                "DesignSystem_DesignSystem.bundle/Assets.car",
            ] {
                assert!(product.join(name).is_file(), "{name}");
            }
            builds.push(bundle(&product).unwrap());
        }
        // Otherwise every start would install the app again.
        assert_eq!(builds[0], builds[1]);
    }
}

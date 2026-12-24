"""Exercise real Cargo and UniFFI artifacts, including a target-dependent API."""
import os
import shutil
from pathlib import Path
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]


def build(directory, platform, *args, failure=None, case="initial"):
    command = [
        "cargo", "run", "--quiet", "--locked", "-p", "whit-build", "--",
        "build", platform, "--manifest-path", directory / "Cargo.toml",
        "--out-dir", directory / "generated", *args,
    ]
    start = time.perf_counter()
    result = subprocess.run(command, cwd=ROOT, text=True, stderr=subprocess.PIPE)
    if failure is None:
        print(f"{platform} {case}: {time.perf_counter() - start:.3f}s", flush=True)
        if result.returncode:
            raise RuntimeError(result.stderr)
    elif result.returncode == 0 or failure not in result.stderr:
        raise AssertionError(result.stderr)
    return result.stderr


def check(directory, platform):
    src = directory / "src"
    src.mkdir()
    (directory / "Cargo.toml").write_text("""
[workspace]
[package]
name = "bridge-test"
version = "0.1.0"
edition = "2024"
[lib]
name = "inventory"
[dependencies]
uniffi = "0.33"
[features]
extra = []
""")
    code = """uniffi::setup_scaffolding!();
#[uniffi::export]
pub fn count() -> u32 { 42 }
#[cfg(feature = "extra")]
#[uniffi::export]
pub fn another() {}
"""
    source = src / "lib.rs"
    source.write_text(code)
    extra = ["--abi", "arm64-v8a,x86_64"] if platform == "android" else []
    build(directory, platform, *extra)
    out = directory / "generated"
    kotlin = out / "kotlin/uniffi/inventory/inventory.kt"
    assert "uniffi_inventory_fn_func_another(" not in kotlin.read_text()
    assert not (out / "kotlin/WhitModels.kt").exists()
    if platform == "host":
        assert (out / "swift/inventory.swift").is_file()
    else:
        assert not (out / "swift").exists()

    before = kotlin.stat().st_mtime_ns
    libs = [p for p in out.rglob("*") if p.suffix in (".so", ".dylib", ".dll")]
    assert len(libs) == (2 if extra else 1)
    previous = libs[0].read_bytes()
    def stamps():
        return {p: (p.stat().st_ino, p.stat().st_mtime_ns)
                for p in out.rglob("*") if p.is_file()}

    unchanged = stamps()
    build(directory, platform, "--locked", *extra, case="no change")
    assert stamps() == unchanged

    source.write_text(code.replace("42", "43"))
    build(directory, platform, "--locked", *extra, case="implementation edit")
    assert kotlin.stat().st_mtime_ns == before
    assert libs[0].read_bytes() != previous

    build(directory, platform, "--features", "extra", *extra, case="API change")
    assert "uniffi_inventory_fn_func_another(" in kotlin.read_text()
    snapshot = {p: p.read_bytes() for p in out.rglob("*") if p.is_file()}
    if platform == "android":
        source.write_text(code.replace('feature = "extra"', 'target_arch = "x86_64"'))
        build(directory, platform, *extra, failure="UniFFI interfaces differ")
    else:
        build(directory, platform, "--query", failure="expected one Whit component")
    # With one slice and no Query, the native generator validates the library.
    source.write_text("pub fn count() -> u32 { 42 }\n")
    single = ["--abi", "arm64-v8a"] if platform == "android" else []
    build(directory, platform, "--no-query", *single, failure="Check for stripped symbols or use --no-bindings")
    assert snapshot == {p: p.read_bytes() for p in out.rglob("*") if p.is_file()}


def package(path):
    return next(l for l in path.read_text().splitlines() if l.startswith("package "))


def check_command(*args):
    # The fixture deliberately panics. Keep its panic hook output on failure.
    result = subprocess.run(args, stderr=subprocess.PIPE, text=True, timeout=30)
    if result.returncode:
        raise RuntimeError(result.stderr)


def compile_kotlin(out, command=False):
    """Compile the generated Kotlin when a compiler and its jars are available."""
    jars = [os.environ.get("JNA_JAR"), os.environ.get("COROUTINES_JAR")]
    if not shutil.which("kotlinc") or not all(jars):
        return "skipped"
    sources = [str(p) for p in (out / "kotlin").rglob("*.kt") if p.name != "WhitCompose.kt"]
    sources += [str(p) for p in (ROOT / "query/kotlin/src/main/kotlin/whit/query").glob("*.kt")]
    if command:
        probe = out / "CommandCheck.kt"
        probe.write_text(KOTLIN_COMMAND)
        sources.extend(["-include-runtime", str(probe)])
    subprocess.run(
        ["kotlinc", "-nowarn", "-classpath", ":".join(jars), "-d", str(out / "kotlin.jar"), *sources],
        check=True,
    )
    if command:
        check_command("java", f"-Djna.library.path={out / 'lib'}", "-cp",
                      ":".join([str(out / "kotlin.jar"), *jars]), "CommandCheckKt")
        return "compiled and ran command checks"
    return "compiled"


def compile_swift(out, embedded=True, command=False):
    """Type-check the generated Swift when a compiler is available, both
    against the runtime built as the WhitQuery module and with the runtime's
    sources in the same module, the two ways query/README.md describes."""
    if not shutil.which("swiftc"):
        return "skipped"
    swift = out / "swift"
    runtime = out / "runtime"
    runtime.mkdir(exist_ok=True)
    subprocess.run(
        ["swiftc", "-swift-version", "6", "-suppress-warnings", "-parse-as-library",
         "-emit-module", "-module-name", "WhitQuery", "-emit-module-path", str(runtime / "WhitQuery.swiftmodule"),
         *map(str, (ROOT / "query/swift").glob("*.swift"))],
        check=True,
    )
    maps = list(swift.glob("*.modulemap"))
    subprocess.run(
        ["swiftc", "-swift-version", "6", "-suppress-warnings", "-typecheck", "-I", str(runtime),
         *map(str, swift.glob("*.swift")),
         *[a for m in maps for a in ("-Xcc", f"-fmodule-map-file={m}")]],
        check=True,
    )
    if not embedded:
        return "type-checked"
    flags = ["-typecheck"]
    if command:
        probe = out / "CommandCheck.swift"
        probe.write_text(SWIFT_COMMAND)
        flags = [probe, "-L", out / "lib", "-lconfig_test", "-Xlinker", "-rpath",
                 "-Xlinker", out / "lib", "-o", out / "command-check"]
    subprocess.run(
        ["swiftc", "-swift-version", "6", "-suppress-warnings", *flags,
         *map(str, swift.glob("*.swift")), *map(str, (ROOT / "query/swift").glob("*.swift")),
         *[a for m in maps for a in ("-Xcc", f"-fmodule-map-file={m}")]],
        check=True,
    )
    if command:
        check_command(out / "command-check")
        return "compiled and ran command checks"
    return "type-checked"


CONFIG_CODE = """use std::sync::Arc;
uniffi::setup_scaffolding!();
whit_tracing::export!();

#[derive(Clone, PartialEq, uniffi::Enum)]
pub enum Failure { Missing }

#[whit_query_uniffi::query(Search)]
fn search(key: String) -> Result<String, Failure> { Ok(key) }

// UniFFI spells URLInfo as UrlInfo, in the other crate's Kotlin package.
#[whit_query_uniffi::query(Link)]
fn link(key: String) -> Result<shared::URLInfo, Failure> { Ok(shared::URLInfo { url: key }) }

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct NoteId(pub String);
uniffi::custom_newtype!(NoteId, String);
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct BigInteger(pub String);
uniffi::custom_newtype!(BigInteger, String);

#[whit_query_uniffi::query(Note)]
fn note(key: NoteId) -> Result<NoteId, Failure> { Ok(key) }

// UniFFI qualifies a value inside an enum by its package, which breaks a
// custom type without type_name, so this one is only a key.
#[whit_query_uniffi::query(Total)]
fn total(key: BigInteger) -> Result<String, Failure> { Ok(key.0) }

// Kotlin names a type thrown as an error LookupException.
#[derive(Clone, Debug, PartialEq, uniffi::Error)]
pub enum LookupError { Missing }
impl std::fmt::Display for LookupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("missing") }
}
impl std::error::Error for LookupError {}

#[whit_query_uniffi::query(Lookup)]
fn lookup(key: String) -> Result<String, LookupError> { Ok(key) }

#[uniffi::export]
pub fn check(key: String) -> Result<String, LookupError> { Ok(key) }

#[uniffi::export]
pub fn event() -> u32 { 1 }

#[uniffi::export]
pub fn save(parent: Option<Arc<WhitTrace>>) -> u32 {
    WhitTrace::scope(parent.as_deref(), || 1)
}
"""

SHARED_CODE = """uniffi::setup_scaffolding!();

#[derive(Clone, PartialEq, uniffi::Record)]
pub struct URLInfo { pub url: String }

#[derive(uniffi::Record)]
pub struct Item { pub id: u32 }

#[uniffi::export]
pub fn make_item(id: u32) -> Item { Item { id } }
"""

# Both crates define Item, so the shared one is renamed to keep the Swift names apart.
TWO_ITEMS = """
#[derive(Clone, PartialEq, uniffi::Record)]
pub struct Item { pub id: u32 }

#[whit_query_uniffi::query(Items)]
fn items(key: u32) -> Result<Item, Failure> { Ok(Item { id: key }) }

// Link the other crate, whose own export returns its Item.
pub use shared::make_item;
"""
# Search's generated names once included WhitSearchStore, which is UniFFI's
# name for this query's store.
WHIT_PREFIX = """
#[whit_query_uniffi::query(WhitSearch)]
fn whit_search(key: String) -> Result<String, Failure> { Ok(key) }
"""
# Kotlin's model classes have type parameters named K, V and E.
SINGLE_LETTER = """
#[whit_query_uniffi::query(K)]
fn k(key: String) -> Result<String, Failure> { Ok(key) }
"""
# Swift nests a protocol named Store in each model class, which must not hide
# this query's handle.
NESTED_NAME = """
#[whit_query_uniffi::query(Store)]
fn store(key: String) -> Result<String, Failure> { Ok(key) }
"""
# Generated code imports or qualifies these, so the component may use them.
IMPORTED_NAMES = """
#[derive(uniffi::Record)]
pub struct Flow { pub id: u32 }
#[derive(uniffi::Record)]
pub struct SideEffect { pub id: u32 }
"""
FLOW_QUERY = """
#[whit_query_uniffi::query(Flow)]
fn flow(key: String) -> Result<String, Failure> { Ok(key) }
"""
# The generated helpers infer a custom input and the Kotlin exception type.
COMMAND = """
#[whit_query_uniffi::command(Submit, notify = external, trace = WhitTrace)]
fn submit(key: NoteId) -> Option<whit_query::command::Invocation<String, LookupError>> {
    assert_ne!(key.0, "admission");
    Some(whit_query::command::Invocation::new(move || {
        assert_ne!(key.0, "execution");
        Ok(key.0)
    }))
}

#[uniffi::export]
pub fn make_submit() -> Arc<SubmitCommand> { SubmitCommand::new() }
"""

# Kotlin spells the state and the command's input. The object is named like a
# protocol nested in other Swift models, and two fields like keywords.
LIVE = COMMAND + """
#[derive(Clone, uniffi::Record)]
pub struct Shown { pub sequence: u64, pub guard: String, pub is_on: bool, pub object: bool }

#[derive(Default, uniffi::Object)]
pub struct Source { listeners: whit_query::live::Listeners<Shown> }

#[whit_query_uniffi::live_model(Form)]
impl Source {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> { Arc::default() }
    pub fn state(&self) -> Shown { self.edit(String::new(), false, false, false) }
    pub fn edit(&self, guard: String, base_is_on: bool, is_on: bool, object: bool) -> Shown { let _ = base_is_on; Shown { sequence: 1, guard, is_on, object } }
    pub fn command(&self) -> Arc<SubmitCommand> { SubmitCommand::new() }
}

// Only what every model needs.
#[derive(Default, uniffi::Object)]
pub struct Clock { listeners: whit_query::live::Listeners<Shown> }

#[whit_query_uniffi::live_model(Time)]
impl Clock {
    pub fn state(&self) -> Shown { Shown { sequence: 1, guard: String::new(), is_on: true, object: true } }
}
"""
LIVE_RENAMES = "".join(f'[bindings.{l}.rename]\nShown = "Visible"\nNoteId = "EditedId"\n' for l in ("swift", "kotlin"))

# Exercise the real FFI boundary. An escaping Rust panic used to trap in
# Swift's try! or escape the coroutine before its completion in Kotlin.
KOTLIN_COMMAND = """
import kotlinx.coroutines.*
import uniffi.config_test.SubmitAction
import uniffi.config_test.SubmitOutcome
import uniffi.config_test.makeSubmit

fun main() = runBlocking {
    makeSubmit().use { command ->
        val action = SubmitAction(command)
        for (input in listOf("admission", "execution")) {
            val result = CompletableDeferred<SubmitOutcome>()
            check(action.submit(this, input) { check(result.complete(it)) })
            check(result.await() == SubmitOutcome.Indeterminate)
            check(!action.isRunning.value && action.error.value == null)
        }
        check(action("ok") == SubmitOutcome.Success("ok"))
    }
}
"""

SWIFT_COMMAND = """
@main struct CommandCheck {
    @MainActor static func main() async throws {
        let action = SubmitAction(makeSubmit())
        for input in ["admission", "execution"] {
            do {
                _ = try await action(input)
                preconditionFailure("Expected an indeterminate outcome")
            } catch SubmitActionError.indeterminate {}
            precondition(!action.isRunning && action.error == nil)
        }
        let value = try await action("ok")
        precondition(value == "ok")
    }
}
"""
SHARED_RENAME = '[bindings.kotlin.rename]\nItem = "OtherItem"\n[bindings.swift.rename]\nItem = "OtherItem"\n'


def case(name, toml=None, query=True, failure=None, warning=None, code="", shared=None,
         embedded=True, contains=()):
    return dict(name=name, toml=toml, query=query, failure=failure, warning=warning,
                code=code, shared=shared, embedded=embedded, contains=contains)


CONFIG_CASES = [
    case("command with renamed input and omitted labels",
         '[bindings.swift]\nomit_argument_labels = true\n[bindings.swift.rename]\nNoteId = "EditedId"\n'
         '[bindings.kotlin.rename]\nNoteId = "EditedId"\n', code=COMMAND),
    case("live models", code=LIVE),
    case("live models with renamed types and omitted labels",
         "[bindings.swift]\nomit_argument_labels = true\n" + LIVE_RENAMES, code=LIVE,
         contains=["changed(state: Visible)", "fun submit(input: EditedId"]),
    case("live model with a renamed field", '[bindings.kotlin.rename]\n"Shown.is_on" = "enabled"\n',
         code=LIVE, failure="renames Shown.is_on"),
    case("live model named like a query", code=LIVE.replace("(Time)", "(Search)"),
         failure="both generate SearchModel"),
    case("excluded invocation", '[bindings.kotlin]\nexclude = ["SubmitInvocation.execute"]\n',
         code=COMMAND, failure="removes SubmitInvocation.execute"),
    case("renamed command input label", '[bindings.swift.rename]\n"SubmitCommand.begin.input" = "edited"\n',
         code=COMMAND, failure="renames SubmitCommand.begin.input"),
    case("renamed invocation parent", '[bindings.swift.rename]\n"SubmitInvocation.execute_traced.parent" = "edited"\n',
         code=COMMAND, failure="renames SubmitInvocation.execute_traced.parent"),
    case("renamed indeterminate outcome", '[bindings.swift.rename]\n"SubmitOutcome.Indeterminate" = "uncertain"\n',
         code=COMMAND, failure="renames SubmitOutcome.Indeterminate"),
    case("default"),
    case("default without query", query=False),
    case("kotlin package", '[bindings.kotlin]\npackage_name = "com.example.editor"\n'),
    case("swift without labels", "[bindings.swift]\nomit_argument_labels = true\n"),
    case("settings for other languages", "[bindings.python]\nanything = 1\n[bindings.ruby]\ncdylib_name = \"x\"\n"),
    case("unrelated rename", '[bindings.kotlin.rename]\nevent = "fire"\n'),
    case("function renamed to a Whit name", '[bindings.kotlin.rename]\nevent = "WhitTrace"\n'),
    case("overload of a used method",
         '[bindings.kotlin.rename]\n"SearchStore.last_read_us" = "invalidate"\n'
         '[bindings.swift.rename]\n"SearchStore.last_read_us" = "invalidate"\n'),
    case("label renamed without labels",
         '[bindings.swift]\nomit_argument_labels = true\n[bindings.swift.rename]\n"SearchStore.observe.key" = "query"\n'),
    case("type renamed to a generated name",
         '[bindings.kotlin.rename]\nFailure = "SearchQueries"\n',
         failure="WhitModels.kt declares SearchQueries, and so does Failure in config_test"),
    case("type named like a generated one",
         code="#[derive(uniffi::Record)]\npub struct SearchQueries { pub id: u32 }\n",
         failure="WhitModels.swift declares SearchQueries, and so does SearchQueries in config_test"),
    case("type named like a runtime one",
         code="#[derive(uniffi::Record)]\npub struct QueryDriver { pub id: u32 }\n",
         failure="WhitModels.swift refers to QueryDriver without a module name, but QueryDriver in config_test takes that name"),
    # With the runtime's sources in the same module, the compiler itself
    # reports this as a redeclaration, so only the WhitQuery module is checked.
    case("type named like a private runtime one",
         code="#[derive(uniffi::Record)]\npub struct ListPage { pub id: u32 }\n", embedded=False),
    case("type in another crate renamed to a generated name",
         shared='[bindings.swift.rename]\nItem = "SearchQueries"\n',
         failure="WhitModels.swift declares SearchQueries, and so does Item in shared"),
    case("types named like imported ones", code=IMPORTED_NAMES),
    case("type renamed like an imported one",
         '[bindings.kotlin.rename]\nFailure = "MutableStateFlow"\n[bindings.swift.rename]\nFailure = "Duration"\n'),
    case("query named like an imported type", code=FLOW_QUERY),
    case("package named like a parameter", '[bindings.kotlin]\npackage_name = "store.catalog"\n'),
    case("query named with a Whit prefix", code=WHIT_PREFIX),
    case("query named like a type parameter", code=SINGLE_LETTER),
    case("query named like a nested protocol", code=NESTED_NAME),
    case("handle renamed in Swift", '[bindings.swift.rename]\nSearch = "SearchHandle"\n'),
    case("inferred type renamed",
         '[bindings.swift.rename]\nSearchPhase = "SearchState"\n'),
    case("inferred type excluded", '[bindings.swift]\nexclude = ["SearchPhase"]\n',
         failure='exclude "SearchPhase" removes SearchPhase, which WhitModels.swift uses'),
    case("unused member excluded",
         '[bindings.kotlin]\nexclude = ["SearchStore.last_read_us"]\n'
         '[bindings.swift]\nexclude = ["SearchStore.last_read_us"]\n'),
    case("same name in another crate renamed", code=TWO_ITEMS, shared=SHARED_RENAME),
    case("renamed custom type",
         '[bindings.kotlin.rename]\nNoteId = "ExternalId"\n[bindings.swift.rename]\nNoteId = "ExternalId"\n'),
    case("custom type with imports",
         '[bindings.kotlin.custom_types.BigInteger]\nimports = ["java.math.BigInteger"]\n'
         'lift = "java.math.BigInteger({})"\nlower = "{}.toString()"\n'),
    case("renamed custom type with imports",
         '[bindings.kotlin.rename]\nBigInteger = "BigDecimal"\n'
         '[bindings.kotlin.custom_types.BigDecimal]\nimports = ["java.math.BigDecimal"]\n'
         'lift = "java.math.BigDecimal({})"\nlower = "{}.toPlainString()"\n'),
    case("renamed application type",
         '[bindings.kotlin.rename]\nFailure = "Problem"\n[bindings.swift.rename]\nFailure = "Problem"\n'),
    case("excluded constructor", '[bindings.kotlin]\nexclude = ["WhitTrace.new"]\n',
         failure='[bindings.kotlin] exclude "WhitTrace.new" removes WhitTrace.new'),
    case("excluded constructor without query", '[bindings.kotlin]\nexclude = ["WhitTrace.new"]\n',
         query=False, warning="skipping the Kotlin tracing helpers"),
    case("renamed field", '[bindings.swift.rename]\n"SearchSnapshot.revision" = "rev"\n',
         failure='rename "SearchSnapshot.revision" = "rev" renames SearchSnapshot.revision'),
    case("renamed label", '[bindings.swift.rename]\n"SearchStore.observe.key" = "query"\n',
         failure="renames SearchStore.observe.key"),
    case("swapped methods",
         '[bindings.swift.rename]\n"SearchStore.refresh" = "discard"\n"SearchStore.discard" = "refresh"\n',
         failure='rename "SearchStore.refresh" = "discard" renames SearchStore.refresh'),
    case("swapped variants",
         '[bindings.kotlin.rename]\n"SearchPayload.Missing" = "Unchanged"\n"SearchPayload.Unchanged" = "Missing"\n',
         failure="renames SearchPayload.Missing"),
    case("unknown setting", "[bindings.swift]\nfuture_option = true\n",
         failure="[bindings.swift] future_option is not a UniFFI 0.33 setting"),
    case("unknown setting without query", "[bindings.swift]\nfuture_option = true\n",
         query=False, warning="skipping the Swift tracing helpers"),
]


def check_config(directory):
    """Generate with uniffi.toml settings and compile what is generated."""
    src = directory / "src"
    src.mkdir()
    shared = directory / "shared"
    (shared / "src").mkdir(parents=True)
    (shared / "Cargo.toml").write_text("""
[package]
name = "shared"
version = "0.1.0"
edition = "2024"
[dependencies]
uniffi = "0.33"
""")
    (shared / "src/lib.rs").write_text(SHARED_CODE)
    deps = {name: (ROOT / path).as_posix() for name, path in [
        ("whit-tracing", "tracing"),
        ("whit-query", "query/rust/whit-query"),
        ("whit-query-uniffi", "query/rust/whit-query-uniffi"),
    ]}
    deps["shared"] = shared.as_posix()
    (directory / "Cargo.toml").write_text("""
[workspace]
members = ["shared"]
[package]
name = "config-test"
version = "0.1.0"
edition = "2024"
[lib]
crate-type = ["cdylib"]
[dependencies]
uniffi = "0.33"
""" + "".join(f'{name} = {{ path = "{path}" }}\n' for name, path in deps.items()))
    out = directory / "generated"
    config = directory / "uniffi.toml"
    shared_config = shared / "uniffi.toml"
    only = os.environ.get("WHIT_CONFIG_CASE")
    for c in CONFIG_CASES:
        if only and c["name"] != only:
            continue
        name, query, failure = c["name"], c["query"], c["failure"]
        (src / "lib.rs").write_text(CONFIG_CODE + c["code"])
        for path, text in [(config, c["toml"]), (shared_config, c["shared"])]:
            path.unlink(missing_ok=True)
            if text:
                path.write_text(text)
        shutil.rmtree(out, ignore_errors=True)
        args = ["--query"] if query else []
        stderr = build(directory, "host", *args, failure=failure, case="config " + name)
        if failure:
            print(f"config {name}: rejected", flush=True)
            continue
        # Only a setting that breaks the helpers may print anything about uniffi.toml.
        notes = [l for l in stderr.splitlines() if "uniffi.toml" in l or "skipping" in l]
        if c["warning"]:
            assert any(c["warning"] in l for l in notes), stderr
        else:
            assert not notes, stderr
        swift = out / "swift/WhitModels.swift"
        models = out / "kotlin/WhitModels.kt"
        assert (out / "kotlin/WhitCompose.kt").exists() == query
        for text in c["contains"]:
            assert text in (out / "kotlin/WhitCompose.kt").read_text(), text
        if c["warning"]:
            # The skipped helpers would call what UniFFI did not emit.
            skipped, kept = (models, swift) if "Kotlin" in c["warning"] else (swift, models)
            assert not skipped.exists() and kept.exists()
        else:
            assert "enum WhitTracing" in swift.read_text()
            assert ("import WhitQuery" in swift.read_text()) == query
            assert "fun currentWhitTrace" in models.read_text()
            # The files must live in the package UniFFI chose for WhitTrace.
            bindings = next((out / "kotlin").rglob("config_test.kt"))
            assert package(models) == package(bindings), (package(models), package(bindings))
        if c["shared"]:
            # The other crate's Item really is in the library and renamed.
            assert any("class OtherItem" in p.read_text() for p in (out / "kotlin").rglob("*.kt"))
        command = c["code"] == COMMAND
        kotlin_status = compile_kotlin(out, command)
        swift_status = compile_swift(out, c["embedded"], command)
        print(f"config {name}: Kotlin {kotlin_status}, Swift {swift_status}", flush=True)

    # A type that is only named WhitTrace gets no helpers.
    if only:
        return
    config.unlink(missing_ok=True)
    shared_config.unlink(missing_ok=True)
    (src / "lib.rs").write_text("""uniffi::setup_scaffolding!();
#[derive(uniffi::Object)]
pub struct WhitTrace;
""")
    shutil.rmtree(out, ignore_errors=True)
    build(directory, "host", case="config lookalike")
    assert not (out / "kotlin/WhitModels.kt").exists()
    assert not (out / "swift/WhitModels.swift").exists()

if __name__ == "__main__":
    # Use the checkout's Cargo configuration and reuse its target cache.
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    os.environ["CARGO_TARGET_DIR"] = str(target)
    target.mkdir(exist_ok=True, parents=True)
    # WHIT_CONFIG_CASE=<name> runs only that uniffi.toml case.
    if not os.environ.get("WHIT_CONFIG_CASE"):
        with tempfile.TemporaryDirectory(dir=target, prefix="whit fixture ") as tmp:
            check(Path(tmp), "android" if "--android" in sys.argv else "host")
    if "--android" not in sys.argv:
        with tempfile.TemporaryDirectory(dir=target, prefix="whit fixture ") as tmp:
            check_config(Path(tmp))

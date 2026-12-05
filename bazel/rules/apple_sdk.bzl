"""Import only the Nix-pinned Apple SDK, never an ambient Xcode installation."""

def _impl(ctx):
    path = ctx.getenv("TOANWOOD_APPLE_SDK")
    if not path or not path.startswith("/nix/store/"):
        fail("macOS builds require the pinned SDK: run nix develop on macOS (TOANWOOD_APPLE_SDK). Cross-builds must explicitly supply that Nix SDK.")
    if not ctx.path(path + "/usr/lib/libSystem.tbd").exists:
        fail("TOANWOOD_APPLE_SDK is not a macOS SDK: " + path)
    ctx.symlink(path, "sdk")
    root = "external/" + ctx.name + "/sdk"
    ctx.file("rust.env", "SDKROOT=${pwd}/" + root + "\n")
    # Ruby.framework has a recursive header symlink and is outside the app's SDK inputs.
    frameworks = [
        "sdk/System/Library/Frameworks/" + directory.basename
        for directory in ctx.path(path + "/System/Library/Frameworks").readdir()
        if directory.basename.endswith(".framework") and directory.basename != "Ruby.framework"
    ]
    stubs = ["sdk/usr/lib/**/*.tbd"] + [framework + "/**/*.tbd" for framework in frameworks]
    headers = ["sdk/usr/include/**"] + [
        framework + "/**/" + pattern
        for framework in frameworks
        for pattern in ["*.h", "*.modulemap"]
    ]
    ctx.file("BUILD.bazel", """
load("@rules_cc//cc:defs.bzl", "cc_library")
package(default_visibility = ["//visibility:public"])
filegroup(name = "link_files", srcs = glob(%s, allow_empty = True))
filegroup(name = "settings", srcs = ["sdk/SDKSettings.json"])
filegroup(name = "headers", srcs = glob(%s, allow_empty = True))
exports_files(["rust.env"])
cc_library(
    name = "link",
    additional_linker_inputs = [":link_files", ":settings"],
    linkopts = ["-F", "%s/System/Library/Frameworks", "-L", "%s/usr/lib"],
)
""" % (json.encode(sorted(stubs)), json.encode(sorted(headers)), root, root))

apple_sdk = repository_rule(implementation = _impl, environ = ["TOANWOOD_APPLE_SDK"], local = True)

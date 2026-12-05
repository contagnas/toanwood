"""Cross-build the macOS app entry point with the pinned C toolchain."""

load("@rules_cc//cc:action_names.bzl", "ACTION_NAMES")
load("@rules_cc//cc:find_cc_toolchain.bzl", "find_cc_toolchain", "use_cc_toolchain")
load("@rules_cc//cc/common:cc_common.bzl", "cc_common")

def _macos_launcher_impl(ctx):
    toolchain = find_cc_toolchain(ctx)
    features = cc_common.configure_features(ctx = ctx, cc_toolchain = toolchain)
    compiler = cc_common.get_tool_for_action(
        action_name = ACTION_NAMES.cpp_link_executable,
        feature_configuration = features,
    )
    executable = ctx.actions.declare_file(ctx.label.name)
    sdk = ctx.file._sdk_settings.dirname
    args = ctx.actions.args()
    args.add_all([
        "-x",
        "objective-c",
        "-fobjc-arc",
        "-O2",
        "-Wno-deprecated-declarations",
        "-isysroot",
        sdk,
        "-idirafter",
        sdk + "/usr/include",
        "-F",
        sdk + "/System/Library/Frameworks",
        "-L",
        sdk + "/usr/lib",
    ])
    args.add(ctx.file.src)
    args.add_all(["-framework", "AppKit", "-framework", "Foundation", "-o"])
    args.add(executable)
    ctx.actions.run(
        executable = compiler,
        arguments = [args],
        inputs = [ctx.file.src, ctx.file._sdk_settings] + ctx.files._sdk_headers + ctx.files._sdk_libraries,
        tools = toolchain.all_files,
        outputs = [executable],
        mnemonic = "ToanWoodMacLauncher",
        toolchain = "@bazel_tools//tools/cpp:toolchain_type",
    )
    return [DefaultInfo(executable = executable)]

macos_launcher = rule(
    implementation = _macos_launcher_impl,
    attrs = {
        "src": attr.label(allow_single_file = [".m"], mandatory = True),
        "_sdk_headers": attr.label(default = "@apple_sdk//:headers"),
        "_sdk_libraries": attr.label(default = "@apple_sdk//:link_files"),
        "_sdk_settings": attr.label(default = "@apple_sdk//:settings", allow_single_file = True),
    },
    executable = True,
    toolchains = use_cc_toolchain(),
    fragments = ["cpp"],
)

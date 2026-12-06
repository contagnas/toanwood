"""Bundle checked TypeScript with the rules_esbuild toolchain."""

load("@aspect_rules_js//js:libs.bzl", "js_lib_helpers")
load(
    "@bazel_lib//lib:copy_to_bin.bzl",
    "COPY_FILE_TO_BIN_TOOLCHAINS",
    "copy_file_to_bin_action",
    "copy_files_to_bin_actions",
)

_ESBUILD_TOOLCHAIN = Label("@aspect_rules_esbuild//esbuild:toolchain_type")

def _ts_bundle_impl(ctx):
    esbuild = ctx.toolchains[_ESBUILD_TOOLCHAIN].esbuildinfo.tool_files[0]
    entry = copy_file_to_bin_action(ctx, ctx.file.entry_point)
    tsconfig = copy_file_to_bin_action(ctx, ctx.file.tsconfig)
    sources = copy_files_to_bin_actions(ctx, ctx.files.srcs)
    dependencies = js_lib_helpers.gather_files_from_js_infos(
        targets = ctx.attr.deps,
        include_sources = True,
        include_types = False,
        include_transitive_sources = True,
        include_transitive_types = False,
        include_npm_sources = True,
    )
    extension = ".mjs" if ctx.attr.platform == "node" else ".js"
    output = ctx.actions.declare_file(ctx.label.name + extension)
    outputs = [output]
    if ctx.attr.css:
        outputs.append(ctx.actions.declare_file(ctx.label.name + ".css"))
    args = ctx.actions.args()
    args.add(entry)
    args.add_all([
        "--bundle",
        "--format=esm",
        "--platform=" + ctx.attr.platform,
        "--jsx=automatic",
        "--minify",
        '--define:process.env.NODE_ENV="production"',
    ])
    args.add(output, format = "--outfile=%s")
    args.add(tsconfig, format = "--tsconfig=%s")

    # Invoke the native binary directly so the action can run with no host tools on PATH.
    ctx.actions.run(
        executable = esbuild,
        arguments = [args],
        inputs = depset([entry, tsconfig] + sources, transitive = [dependencies]),
        outputs = outputs,
        mnemonic = "Esbuild",
    )
    return [
        DefaultInfo(files = depset(outputs)),
        OutputGroupInfo(_validation = depset(ctx.files.checks)),
    ]

ts_bundle = rule(
    implementation = _ts_bundle_impl,
    attrs = {
        "entry_point": attr.label(allow_single_file = [".ts", ".tsx"], mandatory = True),
        "srcs": attr.label_list(allow_files = [".ts", ".tsx"]),
        "deps": attr.label_list(),
        "checks": attr.label_list(),
        "css": attr.bool(),
        "platform": attr.string(default = "browser", values = ["browser", "node"]),
        "tsconfig": attr.label(default = ":tsconfig.json", allow_single_file = [".json"]),
    },
    toolchains = [_ESBUILD_TOOLCHAIN] + COPY_FILE_TO_BIN_TOOLCHAINS,
)

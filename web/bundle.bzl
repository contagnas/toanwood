"""Bundle the React UI with the rules_esbuild toolchain."""

load("@aspect_rules_js//js:libs.bzl", "js_lib_helpers")
load(
    "@bazel_lib//lib:copy_to_bin.bzl",
    "COPY_FILE_TO_BIN_TOOLCHAINS",
    "copy_file_to_bin_action",
    "copy_files_to_bin_actions",
)

_ESBUILD_TOOLCHAIN = Label("@aspect_rules_esbuild//esbuild:toolchain_type")

def _react_bundle_impl(ctx):
    esbuild = ctx.toolchains[_ESBUILD_TOOLCHAIN].esbuildinfo.tool_files[0]
    entry = copy_file_to_bin_action(ctx, ctx.file.entry_point)
    sources = copy_files_to_bin_actions(ctx, ctx.files.srcs)
    dependencies = js_lib_helpers.gather_files_from_js_infos(
        targets = ctx.attr.deps,
        include_sources = True,
        include_types = False,
        include_transitive_sources = True,
        include_transitive_types = False,
        include_npm_sources = True,
    )
    output = ctx.actions.declare_file(ctx.label.name + ".js")
    args = ctx.actions.args()
    args.add(entry)
    args.add_all([
        "--bundle",
        "--format=esm",
        "--jsx=automatic",
        "--minify",
        '--define:process.env.NODE_ENV="production"',
    ])
    args.add(output, format = "--outfile=%s")

    # Invoke the native binary directly so the action can run with no host tools on PATH.
    ctx.actions.run(
        executable = esbuild,
        arguments = [args],
        inputs = depset([entry] + sources, transitive = [dependencies]),
        outputs = [output],
        mnemonic = "Esbuild",
    )
    return [DefaultInfo(files = depset([output]))]

react_bundle = rule(
    implementation = _react_bundle_impl,
    attrs = {
        "entry_point": attr.label(allow_single_file = [".jsx"], mandatory = True),
        "srcs": attr.label_list(allow_files = [".js", ".jsx"]),
        "deps": attr.label_list(),
    },
    toolchains = [_ESBUILD_TOOLCHAIN] + COPY_FILE_TO_BIN_TOOLCHAINS,
)

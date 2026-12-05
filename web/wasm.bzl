"""Build the browser DSP for WASM in the same build as the host application."""

def _browser_platform_impl(_settings, _attr):
    return {"//command_line_option:platforms": ["//:browser_platform"]}

_browser_platform = transition(
    implementation = _browser_platform_impl,
    inputs = [],
    outputs = ["//command_line_option:platforms"],
)

def _browser_wasm_impl(ctx):
    return [DefaultInfo(files = depset(ctx.files.dsp))]

browser_wasm = rule(
    implementation = _browser_wasm_impl,
    attrs = {
        "dsp": attr.label(cfg = _browser_platform, mandatory = True),
        "_allowlist_function_transition": attr.label(
            default = "@bazel_tools//tools/allowlists/function_transition_allowlist",
        ),
    },
)

def _shared_dist_impl(ctx):
    output = ctx.actions.declare_directory(ctx.label.name)
    ctx.actions.symlink(output = output, target_file = ctx.file.dist)
    return [DefaultInfo(files = depset([output]))]

# Both the native compilers and the release assembler consume the same
# architecture-independent output from the execution configuration.
shared_dist = rule(
    implementation = _shared_dist_impl,
    attrs = {"dist": attr.label(cfg = "exec", allow_single_file = True, mandatory = True)},
)

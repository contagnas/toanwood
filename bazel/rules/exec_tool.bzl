"""Expose a host tool as a compile_data input when cross-compiling Rust."""
def _impl(ctx):
    tool = ctx.attr.tool[DefaultInfo]
    return [DefaultInfo(files = depset([ctx.executable.tool], transitive = [tool.files]))]

exec_tool = rule(
    implementation = _impl,
    attrs = {"tool": attr.label(executable = True, cfg = "exec", mandatory = True)},
)

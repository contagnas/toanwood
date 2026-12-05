"""Expose a shared object's link-only interface without shipping it at runtime."""

def _impl(ctx):
    # rules_rust emits -l<name>; Zig requires a .so link name. Its SONAME is
    # deliberately different, so the loader cannot use this link-only file.
    output = ctx.actions.declare_file(ctx.label.name + ".so")
    ctx.actions.symlink(output = output, target_file = ctx.file.src)
    return [DefaultInfo(files = depset([output]))]

link_interface = rule(
    implementation = _impl,
    attrs = {"src": attr.label(allow_single_file = True, mandatory = True)},
)

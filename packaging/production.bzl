"""Assemble the website and desktop installers in one build graph."""

def _platforms(names):
    return {
        name: {"//command_line_option:platforms": ["//bazel/platforms:" + name]}
        for name in names
    }

def _macos_impl(_settings, _attr):
    return _platforms(["macos_x86_64", "macos_aarch64"])

def _desktop_impl(_settings, _attr):
    return _platforms([
        "linux_x86_64",
        "linux_aarch64",
        "linux_musl_x86_64",
        "linux_musl_aarch64",
        "macos_x86_64",
        "macos_aarch64",
    ])

def _windows_impl(_settings, _attr):
    return _platforms(["windows_x86_64"])

def _starter_catalog_impl(_settings, _attr):
    return {"//command_line_option:platforms": ["//bazel/platforms:linux_musl_x86_64"]}

_desktop = transition(implementation = _desktop_impl, inputs = [], outputs = ["//command_line_option:platforms"])
_macos = transition(implementation = _macos_impl, inputs = [], outputs = ["//command_line_option:platforms"])
_windows = transition(implementation = _windows_impl, inputs = [], outputs = ["//command_line_option:platforms"])
_starter_catalog = transition(implementation = _starter_catalog_impl, inputs = [], outputs = ["//command_line_option:platforms"])

def _production_impl(ctx):
    site = ctx.actions.declare_directory(ctx.label.name)
    args = ctx.actions.args()
    inputs = [ctx.file.web, ctx.file.plist, ctx.file.downloads, ctx.file.download_script, ctx.file.linux_script]
    args.add(site.path)
    args.add(ctx.file.web.path)
    args.add(ctx.file.plist)
    args.add(ctx.file.downloads)
    args.add(ctx.file.download_script)
    args.add(ctx.file.linux_script)
    catalog = ctx.executable._starter_catalog
    inputs.append(catalog)
    args.add(catalog)
    for name, app in sorted(ctx.split_attr.desktop.items() + ctx.split_attr.windows_app.items()):
        exe = app[DefaultInfo].files_to_run.executable
        inputs.append(exe)
        args.add(name)
        args.add(exe)
        if name in ctx.split_attr.mac_launcher:
            launcher = ctx.split_attr.mac_launcher[name][DefaultInfo].files_to_run.executable
            inputs.append(launcher)
            args.add(launcher)
    ctx.actions.run(
        executable = ctx.executable._assemble,
        inputs = inputs,
        outputs = [site],
        arguments = [args],
        mnemonic = "ToanWoodProduction",
    )
    return [DefaultInfo(files = depset([site]))]

production_release = rule(
    implementation = _production_impl,
    attrs = {
        "desktop": attr.label(cfg = _desktop, mandatory = True),
        "windows_app": attr.label(cfg = _windows, mandatory = True),
        "mac_launcher": attr.label(cfg = _macos, mandatory = True),
        "web": attr.label(mandatory = True, allow_single_file = True),
        "plist": attr.label(mandatory = True, allow_single_file = True),
        "downloads": attr.label(mandatory = True, allow_single_file = True),
        "download_script": attr.label(mandatory = True, allow_single_file = True),
        "linux_script": attr.label(mandatory = True, allow_single_file = True),
        "_assemble": attr.label(executable = True, cfg = "exec", default = "//packaging:assemble"),
        "_starter_catalog": attr.label(executable = True, cfg = _starter_catalog, default = "//packaging:starter_catalog"),
        "_allowlist_function_transition": attr.label(
            default = "@bazel_tools//tools/allowlists/function_transition_allowlist",
        ),
    },
)

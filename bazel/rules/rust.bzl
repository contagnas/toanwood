"""Rust target helpers, adapted from ~/queensgame/bazel/rules/rust.bzl."""

load(
    "@rules_rust//rust:defs.bzl",
    _rust_binary = "rust_binary",
    _rust_library = "rust_library",
    _rust_test = "rust_test",
)

DEFAULT_EDITION = "2024"

def _default_crate_name(name):
    return name.replace("-", "_")

def binary(name, srcs = ["main.rs"], crate_root = "main.rs", edition = DEFAULT_EDITION, rustc_flags = [], **kwargs):
    _rust_binary(
        name = name,
        srcs = srcs,
        crate_root = crate_root,
        edition = edition,
        rustc_flags = rustc_flags,
        **kwargs
    )

def library(name, srcs = ["lib.rs"], crate_name = None, crate_root = "lib.rs", edition = DEFAULT_EDITION, **kwargs):
    _rust_library(
        name = name,
        srcs = srcs,
        crate_name = crate_name or _default_crate_name(name),
        crate_root = crate_root,
        edition = edition,
        **kwargs
    )

def test(name, crate = None, srcs = None, crate_root = None, edition = DEFAULT_EDITION, **kwargs):
    if crate != None:
        if srcs != None or crate_root != None:
            fail("rust.test cannot set both crate and srcs/crate_root")
        _rust_test(name = name, crate = crate, edition = edition, **kwargs)
        return
    _rust_test(
        name = name,
        srcs = srcs if srcs != None else ["main.rs"],
        crate_root = crate_root if crate_root != None else "main.rs",
        edition = edition,
        **kwargs
    )

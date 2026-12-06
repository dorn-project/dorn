# Canonical fixture registry

`canonical/` is the root of an example SHA-256 Git registry snapshot. It
contains two synthetic packages: a native header-only recipe with a patch
and SHA-256 pin, and a CMake release with SHA-512, cfg/feature wiring and
synthetic vcpkg provenance. Both pin `sources/example.tar`; the HTTPS fixture
URLs use a reserved domain and are not download endpoints.

This fixture mirrors the companion registry's canonical fixture for offline
tests of encoding and content digests.

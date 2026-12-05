# Canonical fixture registry

`canonical/` is the root of an example SHA-256 Git registry snapshot. It
contains two synthetic packages: a native header-only recipe with a patch
and SHA-256 pin, and a CMake release with SHA-512, cfg/feature wiring and
synthetic vcpkg provenance. Both pin `sources/example.tar`; the HTTPS fixture
URLs use a reserved domain and are not download endpoints.

The manifest's validity window is fixed for byte-for-byte tests. Verify its
signature with the pin in [TEST-KEY.txt](TEST-KEY.txt), and use its issuance
time when exercising freshness. The seed is intentionally public and must
never be used for real registries. The companion Dorn crate vendors this
fixture verbatim for offline tests.

# Minimal real excerpt from cpp-pm/hunter cmake/projects/libffi/hunter.cmake
include(hunter_add_version)
include(hunter_pick_scheme)

hunter_add_version(
    PACKAGE_NAME
    libffi
    VERSION
    "3.2.1"
    URL
    "https://sourceware.org/pub/libffi/libffi-3.2.1.tar.gz"
    SHA1
    280c265b789e041c02e5c97815793dfc283fb1e6
)

hunter_pick_scheme(DEFAULT url_sha1_autotools)

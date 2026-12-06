# Minimal real excerpt from cpp-pm/hunter cmake/projects/fmt/hunter.cmake
include(hunter_add_version)
include(hunter_cmake_args)
include(hunter_pick_scheme)

hunter_add_version(
    PACKAGE_NAME
    fmt
    VERSION
    "5.2.1"
    URL
    "https://github.com/fmtlib/fmt/archive/5.2.1.tar.gz"
    SHA1
    8b38f1ecdf137e8ca24e9b66145c1b94fa5f921d
)

hunter_cmake_args(
    fmt
    CMAKE_ARGS
    FMT_TEST=OFF
    FMT_DOC=OFF
)

hunter_pick_scheme(DEFAULT url_sha1_cmake)

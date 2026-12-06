# Minimal real excerpt from cpp-pm/hunter cmake/projects/pip_requests/hunter.cmake
hunter_add_version(
    PACKAGE_NAME
    pip_requests
    VERSION
    2.21.0
    URL
    "https://github.com/kennethreitz/requests/archive/v2.21.0.tar.gz"
    SHA1
    03f02f356fc00936c492f54f4d4a403598e47333
)

hunter_pick_scheme(DEFAULT url_sha1_pip)

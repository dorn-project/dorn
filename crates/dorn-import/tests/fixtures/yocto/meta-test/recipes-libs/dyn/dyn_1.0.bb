LICENSE = "MIT"
SRC_URI = "https://example.org/dyn-${@d.getVar('PV')}.tar.gz"
SRC_URI[sha256sum] = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
inherit cmake

SUMMARY = "Example library"
HOMEPAGE = "https://github.com/example/libbar"
LICENSE = "MIT & BSD-3-Clause"
DEPENDS = "zlib virtual/libgl cmake-native"
DEPENDS:append = " libfoo"
DEPENDS:append:class-target = " openssl"

SRC_URI = "https://github.com/example/${BPN}/archive/v${PV}/${BP}.tar.gz \
           file://0001-fix.patch \
"
SRC_URI[sha256sum] = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"

inherit cmake pkgconfig

do_install:append() {
    FOO = "not an assignment"
}

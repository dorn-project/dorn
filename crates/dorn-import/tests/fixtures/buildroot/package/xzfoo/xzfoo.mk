XZFOO_VERSION = 1.0
XZFOO_SITE = https://example.org
XZFOO_SOURCE = xzfoo-$(XZFOO_VERSION).tar.xz
XZFOO_LICENSE = MIT
$(eval $(meson-package))

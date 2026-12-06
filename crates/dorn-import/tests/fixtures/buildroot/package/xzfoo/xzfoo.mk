XZFOO_VERSION = 1.0
XZFOO_SITE = https://example.org
XZFOO_SOURCE = xzfoo-$(XZFOO_VERSION).tar.xz
XZFOO_LICENSE = (GPL-3.0-only OR Apache-2.0) AND MIT
$(eval $(meson-package))

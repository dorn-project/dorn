LIBFOO_VERSION = 1.4.0
LIBFOO_SITE = $(call github,example,libfoo,v$(LIBFOO_VERSION))
LIBFOO_LICENSE = MIT (library), BSD-3-Clause (tools)
LIBFOO_DEPENDENCIES = host-pkgconf zlib
ifeq ($(BR2_PACKAGE_OPENSSL),y)
LIBFOO_DEPENDENCIES += openssl
endif

$(eval $(cmake-package))
$(eval $(host-cmake-package))

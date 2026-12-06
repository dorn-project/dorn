include $(TOPDIR)/rules.mk

PKG_NAME:=libqux
PKG_VERSION:=0.9.1
PKG_RELEASE:=1

PKG_SOURCE:=$(PKG_NAME)-$(PKG_VERSION).tar.gz
PKG_SOURCE_URL:=https://codeload.github.com/example/libqux/tar.gz/v$(PKG_VERSION)?
PKG_HASH:=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
PKG_LICENSE:=Apache-2.0 MIT

include $(INCLUDE_DIR)/package.mk
include $(INCLUDE_DIR)/cmake.mk

define Package/libqux
  SECTION:=libs
  URL:=https://example.org/libqux
  DEPENDS:=+libpthread +libopenssl \
	+PACKAGE_libqux-tools:zlib
endef

$(eval $(call BuildPackage,libqux))

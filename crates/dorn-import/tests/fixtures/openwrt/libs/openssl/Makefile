include $(TOPDIR)/rules.mk

PKG_NAME:=openssl
PKG_VERSION:=3.5.4
PKG_SOURCE:=$(PKG_NAME)-$(PKG_VERSION).tar.gz
PKG_SOURCE_URL:=http://example.org/old @GITHUB/openssl/openssl/releases/download/openssl-$(PKG_VERSION) https://example.org/source
PKG_HASH:=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
PKG_FIXUP:=autoreconf

include $(INCLUDE_DIR)/package.mk

define Package/libopenssl
  SECTION:=libs
  LICENSE:=Apache-2.0
endef

$(eval $(call BuildPackage,libopenssl))

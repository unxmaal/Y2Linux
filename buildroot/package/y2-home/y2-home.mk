################################################################################
# y2-home: the launcher of sdk/launcher, for images without Reborn.
################################################################################
Y2_HOME_VERSION = 1
Y2_HOME_SITE = $(BR2_EXTERNAL_Y2LINUX_PATH)/../sdk
Y2_HOME_SITE_METHOD = local
Y2_HOME_LICENSE = MIT, Bitstream-Vera (DejaVu glyphs)
Y2_HOME_DEPENDENCIES = libdrm
Y2_HOME_REDISTRIBUTE = NO

define Y2_HOME_BUILD_CMDS
	$(MAKE) -C $(@D) CC="$(TARGET_CC)" CFLAGS="$(TARGET_CFLAGS)" LDFLAGS="$(TARGET_LDFLAGS)" \
		DRM_INCLUDE="$(STAGING_DIR)/usr/include/libdrm" launcher
endef

define Y2_HOME_INSTALL_TARGET_CMDS
	$(INSTALL) -D -m 0755 $(@D)/launcher/launcher $(TARGET_DIR)/usr/bin/y2-home
	$(INSTALL) -D -m 0644 $(Y2_HOME_PKGDIR)/y2-home.json $(TARGET_DIR)/usr/share/y2linux/programs/y2-home.json
endef

$(eval $(generic-package))

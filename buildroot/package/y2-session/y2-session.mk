################################################################################
# y2-session: the boot screen and the start of the program in front.
################################################################################
Y2_SESSION_VERSION = 1
Y2_SESSION_SITE = $(BR2_EXTERNAL_Y2LINUX_PATH)/../tools/graphics
Y2_SESSION_SITE_METHOD = local
Y2_SESSION_LICENSE = GPL-2.0-only, OFL-1.1 (rendered Open Sans text)
Y2_SESSION_DEPENDENCIES = libdrm
Y2_SESSION_REDISTRIBUTE = NO

define Y2_SESSION_BUILD_CMDS
	$(TARGET_CC) $(TARGET_CFLAGS) -Os -Wall -Wextra -Werror -I$(STAGING_DIR)/usr/include/libdrm \
		$(@D)/reborn-splash.c $(TARGET_LDFLAGS) -Wl,-z,relro,-z,now -ldrm -o $(@D)/reborn-splash
	$(TARGET_CC) $(TARGET_CFLAGS) -std=gnu11 -Os -Wall -Wextra -Werror -I$(STAGING_DIR)/usr/include/libdrm \
		$(@D)/y2-curtain.c $(TARGET_LDFLAGS) -Wl,-z,relro,-z,now -ldrm -o $(@D)/y2-curtain
	$(TARGET_CC) $(TARGET_CFLAGS) -std=gnu11 -Os -Wall -Wextra -Werror $(Y2_SESSION_PKGDIR)/y2-app-run.c \
		$(TARGET_LDFLAGS) -Wl,-z,relro,-z,now -o $(@D)/y2-app-run
endef

define Y2_SESSION_INSTALL_TARGET_CMDS
	$(INSTALL) -D -m 0755 $(@D)/reborn-splash $(TARGET_DIR)/usr/libexec/reborn-splash
	$(INSTALL) -D -m 0755 $(@D)/y2-curtain $(TARGET_DIR)/usr/libexec/y2/y2-curtain
	$(INSTALL) -D -m 0755 $(@D)/y2-app-run $(TARGET_DIR)/usr/libexec/y2/y2-app-run
	$(INSTALL) -D -m 0755 $(Y2_SESSION_PKGDIR)/y2-boot-services $(TARGET_DIR)/usr/libexec/y2-boot-services
	$(INSTALL) -D -m 0644 $(Y2_SESSION_PKGDIR)/syslogd.conf $(TARGET_DIR)/etc/default/syslogd
	$(INSTALL) -D -m 0755 $(Y2_SESSION_PKGDIR)/S90y2-session $(TARGET_DIR)/etc/init.d/S90y2-session
	mkdir -p $(TARGET_DIR)/usr/share/y2linux/programs
endef

$(eval $(generic-package))

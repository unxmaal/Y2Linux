################################################################################
# Tailscale: one program, tailscaled and its client by the name it is called.
# Buildroot's Go is older than it needs, so its own comes along (build host only).
################################################################################
Y2_TAILSCALE_VERSION = 1.106.7
Y2_TAILSCALE_SITE = https://github.com/tailscale/tailscale/archive/refs/tags
Y2_TAILSCALE_SOURCE = v$(Y2_TAILSCALE_VERSION).tar.gz
Y2_TAILSCALE_GO = go1.27.4.linux-amd64.tar.gz
Y2_TAILSCALE_EXTRA_DOWNLOADS = https://go.dev/dl/$(Y2_TAILSCALE_GO)
# y2-platform starts it by number, with no rights and no view of the owner's files.
define Y2_TAILSCALE_USERS
	tailscale 989 tailscale 989 * - - - Tailscale
endef
Y2_TAILSCALE_LICENSE = BSD-3-Clause, BSD-2-Clause, MIT, Apache-2.0 (Go modules)
Y2_TAILSCALE_LICENSE_FILES = LICENSE MODULE-LICENSES

# featuretags --min --add=cli,netstack,nattraversal,outboundproxy,dns,health,ipnbus,portmapper,osrouter
Y2_TAILSCALE_OMIT = \
	ace acme advertiseexitnode advertiseroutes androidbin androiddns \
	appconnectors aws bakedroots bird c2n cachenetmap captiveportal capture \
	cliconndiag clientmetrics clientupdate cloud colorable completion \
	completion_scripts conn25 connreject dbus debug debugeventbus \
	debugportmapper desktop_sessions dnsresolvecache doctor drive \
	exitnodehealth favorites flashappliance gro hujsonconf identityfederation \
	iptables kube linkspeed linuxdnsfight listenrawdisco logtail netlog \
	networkmanager oauthkey peerapiclient peerapiserver portlist posture \
	qrcodes relayserver remoteconfig resolved routecheck runtimemetrics \
	sdnotify serve serviceclientprefs ssh synology syslog syspolicy systray \
	taildrop tailnetlock tap tpm tundevstats unixsocketidentity useexitnode \
	useproxy usermetrics useroutes wakeonlan webbrowser webclient
Y2_TAILSCALE_MODULES = $(Y2_TAILSCALE_DL_DIR)/modules-$(Y2_TAILSCALE_VERSION).tar.gz
# Of the archive before compression
Y2_TAILSCALE_MODULES_SHA256 = 31851705291b45a0f1735e26e0d39af16c5bdcdc99f364bde6cb6cb419731099
Y2_TAILSCALE_FETCH = $(Y2_TAILSCALE_PKGDIR)/modules.sh
Y2_TAILSCALE_ENV = GOOS=linux GOARCH=arm GOARM=7 CGO_ENABLED=0 GOTOOLCHAIN=local GOFLAGS=-mod=vendor \
	GOROOT=$(@D)/.go GOCACHE=$(@D)/.cache GOPATH=$(@D)/.path \
	Y2_TAGS=ts_include_cli$(subst $(space),,$(foreach f,$(Y2_TAILSCALE_OMIT),$(comma)ts_omit_$(f)))

# The Go modules, checked against the source's own go.sum, once: a build has no network.
define Y2_TAILSCALE_FETCH_MODULES
	[ -s $(Y2_TAILSCALE_MODULES) ] || $(Y2_TAILSCALE_ENV) sh $(Y2_TAILSCALE_FETCH) \
		$(Y2_TAILSCALE_DL_DIR) $(Y2_TAILSCALE_SOURCE) $(Y2_TAILSCALE_GO) $(Y2_TAILSCALE_MODULES)
endef
Y2_TAILSCALE_POST_DOWNLOAD_HOOKS += Y2_TAILSCALE_FETCH_MODULES

define Y2_TAILSCALE_UNPACK_GO
	mkdir -p $(@D)/.go
	$(TAR) -xzf $(Y2_TAILSCALE_DL_DIR)/$(Y2_TAILSCALE_GO) --strip-components=1 -C $(@D)/.go
	gzip -dc $(Y2_TAILSCALE_MODULES) | sha256sum | grep -q "^$(Y2_TAILSCALE_MODULES_SHA256) "
	$(TAR) -xzf $(Y2_TAILSCALE_MODULES) -C $(@D)
endef
Y2_TAILSCALE_POST_EXTRACT_HOOKS += Y2_TAILSCALE_UNPACK_GO

define Y2_TAILSCALE_BUILD_CMDS
	cd $(@D) && export $(Y2_TAILSCALE_ENV) && .go/bin/go build -p $(PARALLEL_JOBS) -trimpath \
		-buildvcs=false -tags "$$Y2_TAGS" -o tailscaled-y2 -ldflags "-s -w \
		-X tailscale.com/version.longStamp=$(Y2_TAILSCALE_VERSION)-y2 \
		-X tailscale.com/version.shortStamp=$(Y2_TAILSCALE_VERSION)" ./cmd/tailscaled
endef

define Y2_TAILSCALE_INSTALL_TARGET_CMDS
	$(INSTALL) -D -m 0755 $(@D)/tailscaled-y2 $(TARGET_DIR)/usr/sbin/tailscaled
	ln -sf tailscaled $(TARGET_DIR)/usr/sbin/tailscale
endef

$(eval $(generic-package))

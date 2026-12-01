%define name openvox-webui
%define version 0.9.0
%define release 1%{?dist}
%define _builddir %{_topdir}/BUILD/%{name}-%{version}
%define _unitdir /usr/lib/systemd/system
%define debug_package %{nil}

Name:           %{name}
Version:        %{version}
Release:        %{release}
Summary:        Web UI for OpenVox infrastructure management

License:        Apache-2.0
URL:            https://github.com/ffquintella/openvox-webui
Source0:        %{name}-%{version}.tar.gz

BuildRequires:  rust >= 1.75
BuildRequires:  cargo
BuildRequires:  nodejs >= 20
BuildRequires:  npm
BuildRequires:  openssl-devel
BuildRequires:  sqlite-devel
BuildRequires:  gcc
BuildRequires:  make

Requires:       openssl
Requires:       sqlite
Requires:       curl
Requires(pre):  shadow-utils
Requires(post): systemd
Requires(preun): systemd
Requires(postun): systemd

# Recommended for full functionality
Recommends:     puppetdb
Recommends:     puppetserver

%description
OpenVox WebUI provides a modern web interface for managing and monitoring
OpenVox infrastructure. Features include:

 * PuppetDB integration with graphical dashboards and real-time monitoring
 * Puppet CA management for certificate operations
 * Node classification using dynamic rule-based groups
 * Facter template management for external fact generation
 * Role-based access control (RBAC) with fine-grained permissions
 * Multi-tenancy support with organization isolation
 * API key management for automation
 * Comprehensive audit logging
 * Light and dark theme support

%package puppet-reports-helper
Summary:        Puppet report clean-up helper for OpenVox WebUI
Requires:       %{name} = %{version}-%{release}
Requires:       python3
Requires(post): systemd
Requires(preun): systemd

%description puppet-reports-helper
Runs as the puppet user behind a systemd socket and deletes old Puppet server
report files for the system-tidy plugin. Install it only on the host that runs
the Puppet server.

%prep
%setup -q

%build
# Build frontend
cd frontend
npm ci --prefer-offline
npm run build
cd ..

# Build backend
cargo build --release

%install
rm -rf %{buildroot}

# Create directories
install -d %{buildroot}%{_bindir}
install -d %{buildroot}%{_sysconfdir}/openvox-webui
install -d %{buildroot}%{_sysconfdir}/openvox-webui/ssl
install -d %{buildroot}%{_datadir}/openvox-webui/static
install -d %{buildroot}%{_datadir}/openvox-webui/scripts
install -d %{buildroot}%{_localstatedir}/lib/openvox-webui
install -d %{buildroot}%{_localstatedir}/log/openvox
install -d %{buildroot}%{_localstatedir}/log/openvox/webui
install -d %{buildroot}%{_unitdir}

# Install binary
install -m 755 target/release/openvox-webui %{buildroot}%{_bindir}/openvox-webui

# Install scheduled report runner binary
install -m 755 target/release/run-scheduled-reports %{buildroot}%{_bindir}/openvox-webui-scheduled-reports

# Install frontend assets
cp -r frontend/dist/* %{buildroot}%{_datadir}/openvox-webui/static/

# Install configuration
install -m 640 config/config.example.yaml %{buildroot}%{_sysconfdir}/openvox-webui/config.yaml

# Install systemd units
install -m 644 packaging/systemd/openvox-webui.service %{buildroot}%{_unitdir}/openvox-webui.service

# Install configuration script
install -m 755 packaging/scripts/configure-openvox-webui.sh %{buildroot}%{_datadir}/openvox-webui/scripts/configure-openvox-webui.sh

# Install classification instructions
install -m 644 packaging/scripts/classification-instructions.txt %{buildroot}%{_datadir}/openvox-webui/scripts/classification-instructions.txt

# Install Puppet module
install -d %{buildroot}%{_datadir}/openvox-webui/puppet
cp -r puppet/* %{buildroot}%{_datadir}/openvox-webui/puppet/

# Puppet report clean-up helper (sub-package)
install -D -m 755 contrib/prune-puppet-reports \
    %{buildroot}%{_libexecdir}/openvox-webui/prune-puppet-reports
install -D -m 644 contrib/prune-puppet-reports.conf.example \
    %{buildroot}%{_sysconfdir}/openvox-webui/prune-puppet-reports.conf
install -D -m 644 contrib/systemd/openvox-webui-prune-puppet-reports.socket \
    %{buildroot}%{_unitdir}/openvox-webui-prune-puppet-reports.socket
install -D -m 644 contrib/systemd/openvox-webui-prune-puppet-reports@.service \
    %{buildroot}%{_unitdir}/openvox-webui-prune-puppet-reports@.service

%pre
# Create openvox-webui group if it doesn't exist
getent group openvox-webui >/dev/null || groupadd -r openvox-webui

# Create openvox-webui user if it doesn't exist
getent passwd openvox-webui >/dev/null || \
    useradd -r -g openvox-webui -d %{_localstatedir}/lib/openvox-webui \
    -s /sbin/nologin -c "OpenVox WebUI service account" openvox-webui


%post
%systemd_post openvox-webui.service

# Set proper ownership on first install
chown -R openvox-webui:openvox-webui %{_localstatedir}/lib/openvox-webui

# Ensure log directory hierarchy is accessible by the service user
chown openvox-webui:openvox-webui %{_localstatedir}/log/openvox
chmod 750 %{_localstatedir}/log/openvox
chown -R openvox-webui:openvox-webui %{_localstatedir}/log/openvox/webui
chmod 750 %{_localstatedir}/log/openvox/webui

# Ensure r10k cache directory exists and is writable by openvox-webui
# This is needed for Code Deploy functionality
if [ -d /opt/puppetlabs/puppet/cache ]; then
    mkdir -p /opt/puppetlabs/puppet/cache/r10k
    chown -R openvox-webui:openvox-webui /opt/puppetlabs/puppet/cache/r10k
    chmod 750 /opt/puppetlabs/puppet/cache/r10k
fi

# Ensure puppet code environments directory is writable by openvox-webui
# This is where r10k deploys puppet code
if [ -d /etc/puppetlabs/code ]; then
    mkdir -p /etc/puppetlabs/code/environments
    chown -R openvox-webui:openvox-webui /etc/puppetlabs/code/environments
    chmod 750 /etc/puppetlabs/code/environments

    # puppetserver (user 'puppet') must still be able to read the environments;
    # grant that through membership in the openvox-webui group
    if getent passwd puppet >/dev/null 2>&1; then
        usermod -a -G openvox-webui puppet || true
        echo "Added 'puppet' to the openvox-webui group; restart puppetserver to apply"
    fi
fi

# Run interactive configuration on first install (not upgrade)
if [ $1 -eq 1 ]; then
    # Check if we're in an interactive terminal
    if [ -t 0 ] && [ -t 1 ]; then
        echo ""
        echo "╔══════════════════════════════════════════════════════════════════╗"
        echo "║     OpenVox WebUI - Interactive Configuration Available          ║"
        echo "╚══════════════════════════════════════════════════════════════════╝"
        echo ""
        echo "OpenVox WebUI can automatically detect and configure integration"
        echo "with PuppetDB and Puppet CA on this system."
        echo ""

        # Prompt for interactive configuration
        read -p "Would you like to run the interactive configuration now? [Y/n] " -r REPLY
        REPLY=${REPLY:-Y}

        if [[ $REPLY =~ ^[Yy]$ ]]; then
            %{_datadir}/openvox-webui/scripts/configure-openvox-webui.sh
        else
            # Set basic permissions and show manual instructions
            chown root:openvox-webui %{_sysconfdir}/openvox-webui/config.yaml

            echo ""
            echo "Skipping interactive configuration."
            echo ""
            echo "You can run the configuration script later:"
            echo "  %{_datadir}/openvox-webui/scripts/configure-openvox-webui.sh"
            echo ""
            echo "Or manually configure:"
            echo "  1. Edit /etc/openvox-webui/config.yaml"
            echo "  2. Generate or install TLS certificates in /etc/openvox-webui/ssl/"
            echo "  3. Start the service: systemctl start openvox-webui"
            echo "  4. Enable on boot: systemctl enable openvox-webui"
            echo ""
            echo "Default admin credentials (change immediately!):"
            echo "  Username: admin"
            echo "  Password: admin"
            echo ""
        fi
    else
        # Non-interactive installation (e.g., automated deployment)
        # Run configuration in non-interactive mode
        %{_datadir}/openvox-webui/scripts/configure-openvox-webui.sh --non-interactive
    fi
else
    # Upgrade - just set permissions
    chown root:openvox-webui %{_sysconfdir}/openvox-webui/config.yaml 2>/dev/null || true
    echo ""
    echo "OpenVox WebUI has been upgraded to version %{version}!"
    echo ""
    echo "Your existing configuration has been preserved."
    echo "To reconfigure, run:"
    echo "  %{_datadir}/openvox-webui/scripts/configure-openvox-webui.sh"
    echo ""
fi

# Always show Puppet classification instructions
echo ""
echo "╔══════════════════════════════════════════════════════════════════╗"
echo "║          PUPPET NODE CLASSIFICATION - Quick Start                ║"
echo "╚══════════════════════════════════════════════════════════════════╝"
echo ""
echo "To enable automatic class assignment to Puppet agents:"
echo ""
echo "1. Copy the Puppet module to your Puppet server:"
echo "   cp -r %{_datadir}/openvox-webui/puppet \\"
echo "     /etc/puppetlabs/code/environments/production/modules/openvox_webui"
echo ""
echo "2. Add to your site.pp or node classification:"
echo "   class { 'openvox_webui::client':"
echo "     api_url          => 'https://<YOUR_SERVER>:5051',"
echo "     use_puppet_certs => true,"
echo "   }"
echo "   include openvox_webui::classification"
echo ""
echo "3. Define groups with classes in OpenVox WebUI"
echo ""
echo "Full instructions: %{_datadir}/openvox-webui/scripts/classification-instructions.txt"
echo ""

%preun
# Stop and disable service on uninstall (not upgrade)
if [ $1 -eq 0 ]; then
    # Package removal
    /usr/bin/systemctl --no-reload disable openvox-webui.service >/dev/null 2>&1 || :
    /usr/bin/systemctl stop openvox-webui.service >/dev/null 2>&1 || :
fi

%postun
# Reload systemd and restart service on upgrade
/usr/bin/systemctl daemon-reload >/dev/null 2>&1 || :
if [ $1 -ge 1 ]; then
    # Package upgrade
    /usr/bin/systemctl try-restart openvox-webui.service >/dev/null 2>&1 || :
fi

# On complete removal (not upgrade)
if [ $1 -eq 0 ]; then
    # Remove log files but preserve data directory
    rm -rf %{_localstatedir}/log/openvox/webui
fi

%files
%license LICENSE
%doc README.md CHANGELOG.md ROADMAP.md
%{_bindir}/openvox-webui
%{_bindir}/openvox-webui-scheduled-reports
%dir %{_sysconfdir}/openvox-webui
%dir %attr(750,root,openvox-webui) %{_sysconfdir}/openvox-webui/ssl
%config(noreplace) %attr(640,root,openvox-webui) %{_sysconfdir}/openvox-webui/config.yaml
%{_datadir}/openvox-webui/static
%dir %{_datadir}/openvox-webui/scripts
%attr(755,root,root) %{_datadir}/openvox-webui/scripts/configure-openvox-webui.sh
%attr(644,root,root) %{_datadir}/openvox-webui/scripts/classification-instructions.txt
%{_datadir}/openvox-webui/puppet
%attr(750,openvox-webui,openvox-webui) %{_localstatedir}/lib/openvox-webui
%dir %attr(750,openvox-webui,openvox-webui) %{_localstatedir}/log/openvox
%attr(750,openvox-webui,openvox-webui) %{_localstatedir}/log/openvox/webui
%{_unitdir}/openvox-webui.service

%files puppet-reports-helper
%attr(755,root,root) %{_libexecdir}/openvox-webui/prune-puppet-reports
%config(noreplace) %attr(644,root,root) %{_sysconfdir}/openvox-webui/prune-puppet-reports.conf
%{_unitdir}/openvox-webui-prune-puppet-reports.socket
%{_unitdir}/openvox-webui-prune-puppet-reports@.service

%changelog
* Wed Dec 18 2024 OpenVox Team <team@openvox.io> - 0.9.0-1
- Security hardening: rate limiting, security headers, TLS 1.3 default
- Multi-tenancy with organization isolation
- API key management for automation
- Comprehensive audit logging
- Light/dark theme support
- Performance optimizations (N+1 query fixes, lazy loading)

* Mon Dec 16 2024 OpenVox Team <team@openvox.io> - 0.8.0-1
- Puppet CA management (sign, reject, revoke, renew)
- RBAC improvements with database-backed roles
- Node classification engine
- Dashboard visualizations

* Mon Dec 02 2024 OpenVox Team <team@openvox.io> - 0.1.0-1
- Initial release
- Basic backend with Axum framework
- React frontend with TypeScript
- RBAC foundation with system roles
- PuppetDB integration support

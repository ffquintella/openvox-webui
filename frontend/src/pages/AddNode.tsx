import { useState, useEffect } from 'react';
import { Link } from 'react-router-dom';
import {
  ArrowLeft,
  Copy,
  Check,
  Terminal,
  Server,
  Package,
  AlertTriangle,
  ExternalLink,
} from 'lucide-react';
import { api } from '../services/api';
import type { BootstrapConfigResponse } from '../types';

export default function AddNode() {
  const [config, setConfig] = useState<BootstrapConfigResponse | null>(null);
  const [copied, setCopied] = useState(false);
  const [copiedWindows, setCopiedWindows] = useState(false);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [ignoreSsl, setIgnoreSsl] = useState(false);
  // OpenVox major release to install; null means "the server's default"
  const [selectedVersion, setSelectedVersion] = useState<string | null>(null);

  useEffect(() => {
    const fetchConfig = async () => {
      try {
        const data = await api.getBootstrapConfig();
        setConfig(data);
      } catch (err) {
        setError('Failed to load bootstrap configuration');
        console.error('Bootstrap config error:', err);
      } finally {
        setLoading(false);
      }
    };
    fetchConfig();
  }, []);

  // Build the curl command using the openvox_server_url for the hostname
  // This assumes the WebUI is accessible on the same hostname as the OpenVox server
  const protocol = window.location.protocol;
  const serverHost = config?.openvox_server_url || window.location.host;
  // When SSL validation is disabled, use curl's -k (insecure) flag on Linux
  // and a permissive certificate validation callback on Windows.
  const curlFlags = ignoreSsl ? '-ksSL' : '-sSL';
  // OpenVox 9 is the default release; the scripts install whatever release the
  // server is configured for unless ?version= asks for another one.
  const defaultVersion = config?.openvox_version || '9';
  const supportedVersions = config?.supported_openvox_versions ?? ['8', '9'];
  const openvoxVersion = selectedVersion ?? defaultVersion;
  const versionQuery = openvoxVersion === defaultVersion ? '' : `?version=${openvoxVersion}`;
  const scriptUrl = `${protocol}//${serverHost}/api/v1/bootstrap/script${versionQuery}`;
  const windowsScriptUrl = `${protocol}//${serverHost}/api/v1/bootstrap/windows-script${versionQuery}`;
  // The URL is quoted when it carries a query string so shells do not glob the "?"
  const curlUrl = versionQuery ? `'${scriptUrl}'` : scriptUrl;
  const curlCommand = `curl ${curlFlags} ${curlUrl} | sudo bash`;

  // When SSL validation is disabled, use Invoke-WebRequest's -SkipCertificateCheck
  // flag (works better than the ServicePointManager callback). Otherwise ensure a
  // modern TLS protocol is negotiated for older Windows PowerShell defaults.
  const winIwrFlags = ignoreSsl ? '-SkipCertificateCheck ' : '';
  const winTlsPrefix = ignoreSsl
    ? ''
    : '[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; ';
  const windowsCommand = `${winTlsPrefix}iex (iwr ${winIwrFlags}'${windowsScriptUrl}').Content`;

  const handleCopy = () => {
    navigator.clipboard.writeText(curlCommand);
    setCopied(true);
    setTimeout(() => setCopied(false), 2000);
  };

  const handleCopyWindows = () => {
    navigator.clipboard.writeText(windowsCommand);
    setCopiedWindows(true);
    setTimeout(() => setCopiedWindows(false), 2000);
  };

  if (loading) {
    return (
      <div className="flex items-center justify-center h-64">
        <div className="animate-spin rounded-full h-8 w-8 border-b-2 border-primary-600" />
      </div>
    );
  }

  if (error) {
    return (
      <div className="flex items-center justify-center h-64">
        <div className="text-center">
          <AlertTriangle className="w-12 h-12 mx-auto mb-4 text-red-400" />
          <h2 className="text-lg font-semibold text-gray-900 mb-2">Error</h2>
          <p className="text-gray-500">{error}</p>
        </div>
      </div>
    );
  }

  const isConfigured = config?.openvox_server_url;

  return (
    <div>
      {/* Header */}
      <div className="flex items-center gap-4 mb-8">
        <Link to="/nodes" className="p-2 rounded-lg hover:bg-gray-100 transition-colors">
          <ArrowLeft className="w-5 h-5 text-gray-600" />
        </Link>
        <div>
          <h1 className="text-2xl font-bold text-gray-900">Add Node</h1>
          <p className="text-gray-500">Bootstrap a new node to join your Puppet infrastructure</p>
        </div>
      </div>

      {/* Warning if not configured */}
      {!isConfigured && (
        <div className="card bg-amber-50 border-amber-200 mb-6">
          <div className="flex items-start gap-3">
            <AlertTriangle className="w-5 h-5 text-amber-600 mt-0.5 flex-shrink-0" />
            <div>
              <h3 className="font-medium text-amber-800">Configuration Required</h3>
              <p className="text-amber-700 text-sm mt-1">
                The OpenVox Server URL has not been configured. Please configure it in{' '}
                <Link to="/settings" className="underline font-medium">
                  Settings
                </Link>{' '}
                before bootstrapping nodes.
              </p>
              <p className="text-amber-700 text-sm mt-2">
                Add the following to your{' '}
                <code className="bg-amber-100 px-1 rounded">config.yaml</code>:
              </p>
              <pre className="bg-amber-100 text-amber-900 p-2 rounded mt-2 text-xs overflow-x-auto">
                {`node_bootstrap:
  openvox_server_url: "openvox.example.com"
  repository_base_url: "https://yum.example.com/openvox"
  agent_package_name: "openvox-agent"`}
              </pre>
            </div>
          </div>
        </div>
      )}

      {/* Configuration Summary */}
      <div className="card mb-6">
        <h2 className="text-lg font-semibold mb-4 flex items-center gap-2">
          <Server className="w-5 h-5 text-primary-600" />
          Configuration
        </h2>
        <div className="grid grid-cols-1 md:grid-cols-2 gap-4 text-sm">
          <div className="flex justify-between py-2 border-b border-gray-100">
            <span className="text-gray-500">OpenVox Server</span>
            <span className="font-medium text-gray-900">
              {config?.openvox_server_url || <span className="text-amber-600">Not configured</span>}
            </span>
          </div>
          <div className="flex justify-between py-2 border-b border-gray-100">
            <span className="text-gray-500">Package</span>
            <span className="font-medium text-gray-900">
              {config?.agent_package_name || 'openvox-agent'}
            </span>
          </div>
          <div className="flex justify-between py-2 border-b border-gray-100">
            <span className="text-gray-500">OpenVox version</span>
            <span className="font-medium text-gray-900">
              {openvoxVersion}
              {openvoxVersion === defaultVersion && ' (default)'}
            </span>
          </div>
          {config?.repository_base_url && (
            <div className="flex justify-between py-2 border-b border-gray-100 md:col-span-2">
              <span className="text-gray-500">Repository URL</span>
              <span className="font-mono text-xs text-gray-900 truncate ml-4">
                {config.repository_base_url}
              </span>
            </div>
          )}
        </div>
      </div>

      {/* Bootstrap Options */}
      <div className="card mb-6">
        <h2 className="text-lg font-semibold mb-4">Options</h2>
        <div className="mb-4">
          <label htmlFor="openvox-version" className="block font-medium text-gray-900">
            OpenVox version
          </label>
          <select
            id="openvox-version"
            value={openvoxVersion}
            onChange={(e) => setSelectedVersion(e.target.value)}
            className="mt-1 block w-56 px-3 py-2 bg-white border border-gray-300 rounded-lg text-sm focus:ring-2 focus:ring-primary-500 focus:border-primary-500"
          >
            {supportedVersions.map((v) => (
              <option key={v} value={v}>
                OpenVox {v}
                {v === defaultVersion ? ' (default)' : ''}
              </option>
            ))}
          </select>
          <span className="block text-sm text-gray-500 mt-0.5">
            Major release the bootstrap script installs. Adds{' '}
            <code className="bg-gray-100 px-1 rounded">?version=N</code> to the script URL when it
            differs from the server default.
          </span>
        </div>
        <label className="flex items-start gap-3 cursor-pointer">
          <input
            type="checkbox"
            checked={ignoreSsl}
            onChange={(e) => setIgnoreSsl(e.target.checked)}
            className="mt-1 h-4 w-4 rounded border-gray-300 text-primary-600 focus:ring-primary-500"
          />
          <span>
            <span className="font-medium text-gray-900">Ignore SSL certificates *</span>
            <span className="block text-sm text-gray-500 mt-0.5">
              Disables TLS certificate validation when downloading the bootstrap script (adds{' '}
              <code className="bg-gray-100 px-1 rounded">-k</code> on Linux and
              <code className="bg-gray-100 px-1 rounded">-SkipCertificateCheck</code> on Windows).
              Use only with trusted self-signed servers.
            </span>
          </span>
        </label>
      </div>

      {/* Bootstrap Command */}
      <div className="card mb-6">
        <h2 className="text-lg font-semibold mb-4 flex items-center gap-2">
          <Terminal className="w-5 h-5 text-primary-600" />
          Bootstrap Command
        </h2>
        <p className="text-gray-600 mb-4">
          Run this command on the new node to install and configure the Puppet agent:
        </p>
        <div className="relative">
          <pre className="bg-gray-900 text-gray-100 p-4 rounded-lg overflow-x-auto font-mono text-sm">
            {curlCommand}
          </pre>
          <button
            onClick={handleCopy}
            disabled={!isConfigured}
            className="absolute top-2 right-2 p-2 rounded-lg bg-gray-800 hover:bg-gray-700 transition-colors disabled:opacity-50 disabled:cursor-not-allowed"
            title={isConfigured ? 'Copy to clipboard' : 'Configure Puppet Server URL first'}
          >
            {copied ? (
              <Check className="w-4 h-4 text-green-400" />
            ) : (
              <Copy className="w-4 h-4 text-gray-400" />
            )}
          </button>
        </div>
        {!isConfigured && (
          <p className="text-sm text-amber-600 mt-2">
            Configure the Puppet Server URL before using this command.
          </p>
        )}
      </div>

      {/* Advanced Options */}
      <div className="card mb-6">
        <h2 className="text-lg font-semibold mb-4">Advanced Options</h2>
        <div className="space-y-4">
          <div>
            <h3 className="font-medium text-gray-700 mb-2">Non-Interactive Mode</h3>
            <p className="text-gray-600 text-sm mb-2">
              For automated deployments, use the non-interactive flag:
            </p>
            <pre className="bg-gray-100 text-gray-800 p-3 rounded-lg font-mono text-sm overflow-x-auto">
              {`${curlCommand.replace('| sudo bash', '| sudo bash -s -- --non-interactive')}`}
            </pre>
          </div>
          <div>
            <h3 className="font-medium text-gray-700 mb-2">Dry Run Mode</h3>
            <p className="text-gray-600 text-sm mb-2">
              To see what the script will do without making changes:
            </p>
            <pre className="bg-gray-100 text-gray-800 p-3 rounded-lg font-mono text-sm overflow-x-auto">
              {`${curlCommand.replace('| sudo bash', '| sudo bash -s -- --dry-run')}`}
            </pre>
          </div>
        </div>
      </div>

      {/* Windows Bootstrap */}
      <div className="card mb-6">
        <h2 className="text-lg font-semibold mb-4 flex items-center gap-2">
          <Terminal className="w-5 h-5 text-blue-600" />
          Windows Bootstrap
        </h2>
        <p className="text-gray-600 mb-4">
          Run this command in an <strong>elevated PowerShell</strong> (Run as Administrator) on the
          Windows node:
        </p>
        {ignoreSsl && (
          <p className="text-sm text-amber-600 mb-4 flex items-start gap-2">
            <AlertTriangle className="w-4 h-4 mt-0.5 shrink-0" />
            <span>
              Run this with <strong>PowerShell 7</strong> (
              <code className="bg-gray-100 px-1 rounded">pwsh</code>). The{' '}
              <code className="bg-gray-100 px-1 rounded">-SkipCertificateCheck</code> flag is not
              available in Windows PowerShell 5.1.
            </span>
          </p>
        )}
        <div className="relative">
          <pre className="bg-gray-900 text-gray-100 p-4 rounded-lg overflow-x-auto font-mono text-sm">
            {windowsCommand}
          </pre>
          <button
            onClick={handleCopyWindows}
            disabled={!isConfigured}
            className="absolute top-2 right-2 p-2 rounded-lg bg-gray-800 hover:bg-gray-700 transition-colors disabled:opacity-50 disabled:cursor-not-allowed"
            title={isConfigured ? 'Copy to clipboard' : 'Configure Puppet Server URL first'}
          >
            {copiedWindows ? (
              <Check className="w-4 h-4 text-green-400" />
            ) : (
              <Copy className="w-4 h-4 text-gray-400" />
            )}
          </button>
        </div>
        {!isConfigured && (
          <p className="text-sm text-amber-600 mt-2">
            Configure the Puppet Server URL before using this command.
          </p>
        )}

        <div className="mt-4 space-y-4">
          <div>
            <h3 className="font-medium text-gray-700 mb-2">Non-Interactive Mode</h3>
            <p className="text-gray-600 text-sm mb-2">For automated deployments:</p>
            <pre className="bg-gray-100 text-gray-800 p-3 rounded-lg font-mono text-sm overflow-x-auto">
              {`${winTlsPrefix}$script = (iwr ${winIwrFlags}'${windowsScriptUrl}').Content; & ([scriptblock]::Create($script)) -NonInteractive`}
            </pre>
          </div>
          <div>
            <h3 className="font-medium text-gray-700 mb-2">Dry Run Mode</h3>
            <p className="text-gray-600 text-sm mb-2">
              To see what the script will do without making changes:
            </p>
            <pre className="bg-gray-100 text-gray-800 p-3 rounded-lg font-mono text-sm overflow-x-auto">
              {`${winTlsPrefix}$script = (iwr ${winIwrFlags}'${windowsScriptUrl}').Content; & ([scriptblock]::Create($script)) -DryRun`}
            </pre>
          </div>
        </div>
      </div>

      {/* Instructions */}
      <div className="card">
        <h2 className="text-lg font-semibold mb-4 flex items-center gap-2">
          <Package className="w-5 h-5 text-primary-600" />
          What the Script Does
        </h2>
        <ol className="list-decimal list-inside space-y-2 text-gray-600">
          <li>Detects the operating system (RHEL/CentOS, Debian/Ubuntu, etc.)</li>
          <li>Configures the package repository for OpenVox/Puppet packages</li>
          <li>
            Installs the{' '}
            <code className="bg-gray-100 px-1 rounded">
              {config?.agent_package_name || 'openvox-agent'}
            </code>{' '}
            package
          </li>
          <li>
            Configures <code className="bg-gray-100 px-1 rounded">puppet.conf</code> with the Puppet
            Server URL
          </li>
          <li>Runs the Puppet agent to submit a certificate signing request</li>
          <li>Enables and starts the Puppet agent service so the node checks in unattended</li>
        </ol>

        <div className="mt-6 p-4 bg-blue-50 rounded-lg">
          <p className="text-sm text-blue-800">
            <strong>Next Step:</strong> After running the bootstrap script, you will need to sign
            the node's certificate. You can do this from the{' '}
            <Link to="/ca" className="underline font-medium inline-flex items-center gap-1">
              CA Management <ExternalLink className="w-3 h-3" />
            </Link>{' '}
            page.
          </p>
        </div>

        <div className="mt-4 p-4 bg-gray-50 rounded-lg">
          <h3 className="font-medium text-gray-700 mb-2">Supported Operating Systems</h3>
          <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
            <div>
              <h4 className="text-sm font-medium text-gray-600 mb-1">Linux</h4>
              <ul className="grid grid-cols-1 gap-1 text-sm text-gray-600">
                <li>RHEL / CentOS / Rocky / AlmaLinux 7, 8, 9</li>
                <li>Ubuntu 18.04, 20.04, 22.04, 24.04</li>
                <li>Debian 10, 11, 12, 13</li>
                <li>SLES / openSUSE 12, 15</li>
                <li>Amazon Linux 2, 2023</li>
              </ul>
            </div>
            <div>
              <h4 className="text-sm font-medium text-gray-600 mb-1">Windows</h4>
              <ul className="grid grid-cols-1 gap-1 text-sm text-gray-600">
                <li>Windows Server 2016, 2019, 2022, 2025</li>
                <li>Windows 10, 11</li>
              </ul>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}

import { useState, useMemo } from 'react';
import { useQuery } from '@tanstack/react-query';
import { Link } from 'react-router-dom';
import {
  useOutdatedSoftwareNodes,
  useComplianceCategoryNodes,
  usePatchAgeBucketNodes,
} from '../hooks/useUpdates';
import {
  PieChart,
  Pie,
  Cell,
  ResponsiveContainer,
  BarChart,
  Bar,
  LineChart,
  Line,
  XAxis,
  YAxis,
  CartesianGrid,
  Tooltip,
  Legend,
} from 'recharts';
import {
  Server,
  CheckCircle,
  XCircle,
  AlertCircle,
  Clock,
  Search,
  Filter,
  RefreshCw,
  Activity,
  ArrowRight,
  ShieldAlert,
  X,
  Loader2,
  ExternalLink,
} from 'lucide-react';
import { api } from '../services/api';
import { useVulnerabilityDashboard } from '../hooks/useCve';
import PluginWidgets from '../components/plugins/PluginWidgets';
import type { Node, NodeCategory } from '../types';

const COLORS = {
  changed: '#22c55e',
  unchanged: '#3b82f6',
  failed: '#ef4444',
  unreported: '#f59e0b',
};

// Node health status type
type HealthStatus = 'healthy' | 'warning' | 'critical' | 'unknown';

function getNodeHealth(node: Node): HealthStatus {
  if (!node.report_timestamp) return 'unknown';

  const lastReport = new Date(node.report_timestamp);
  const hoursSinceReport = (Date.now() - lastReport.getTime()) / (1000 * 60 * 60);

  if (hoursSinceReport > 24) return 'critical';
  if (hoursSinceReport > 6) return 'warning';

  switch (node.latest_report_status) {
    case 'failed':
      return 'critical';
    case 'changed':
    case 'unchanged':
      return 'healthy';
    default:
      return 'unknown';
  }
}

function getHealthColor(status: HealthStatus): string {
  switch (status) {
    case 'healthy':
      return 'bg-success-500';
    case 'warning':
      return 'bg-warning-500';
    case 'critical':
      return 'bg-danger-500';
    default:
      return 'bg-gray-400';
  }
}

function formatTimeAgo(dateString: string | null | undefined): string {
  if (!dateString) return 'Never';

  const date = new Date(dateString);
  const now = Date.now();
  const diffMs = now - date.getTime();
  const diffMins = Math.floor(diffMs / (1000 * 60));
  const diffHours = Math.floor(diffMs / (1000 * 60 * 60));
  const diffDays = Math.floor(diffMs / (1000 * 60 * 60 * 24));

  if (diffMins < 1) return 'Just now';
  if (diffMins < 60) return `${diffMins}m ago`;
  if (diffHours < 24) return `${diffHours}h ago`;
  if (diffDays < 7) return `${diffDays}d ago`;

  return date.toLocaleDateString();
}

export default function Dashboard() {
  const [searchQuery, setSearchQuery] = useState('');
  const [statusFilter, setStatusFilter] = useState<string>('all');

  // Drill-down state for inventory compliance
  const [selectedCompliance, setSelectedCompliance] = useState<string | null>(null);
  const [selectedSoftware, setSelectedSoftware] = useState<{
    name: string;
    softwareType: string;
  } | null>(null);
  const [selectedPatchAgeBucket, setSelectedPatchAgeBucket] = useState<string | null>(null);
  // Drill-down for the top stat cards (Healthy / Failed / Warning / Unreported)
  const [selectedNodeCategory, setSelectedNodeCategory] = useState<NodeCategory | null>(null);
  const { data: categoryData, isLoading: categoryLoading } = useQuery({
    queryKey: ['nodes', 'by-category', selectedNodeCategory],
    queryFn: () => api.getNodesByCategory(selectedNodeCategory as NodeCategory),
    enabled: selectedNodeCategory !== null,
  });
  const {
    data: nodes = [],
    isLoading: nodesLoading,
    refetch: refetchNodes,
  } = useQuery({
    queryKey: ['nodes'],
    queryFn: api.getNodes,
  });

  // Fleet-wide aggregate counts computed server-side. The plain node list
  // above is capped at the configured page size (default 100), so the stat
  // cards and status-distribution chart are driven by these aggregates
  // instead to stay accurate on large fleets.
  const { data: nodeStats, refetch: refetchNodeStats } = useQuery({
    queryKey: ['nodeStats'],
    queryFn: api.getNodeStats,
  });

  // Recent-reports list at the bottom of the page. Small page size — the
  // weekly trend chart is now powered by the pre-aggregated daily summary
  // below, so this no longer needs to pull thousands of reports.
  const {
    data: reports = [],
    isLoading: reportsLoading,
    refetch: refetchReports,
  } = useQuery({
    queryKey: ['reports', 'recent'],
    queryFn: () =>
      api.getReports({
        limit: 10,
        order_by: 'end_time',
        order_dir: 'desc',
      }),
  });

  // Pre-aggregated per-day counts that drive the Weekly Activity Trend
  // chart. Refreshed hourly on the backend so this stays a single tiny
  // request regardless of fleet size.
  const { data: dailySummary = [], refetch: refetchDailySummary } = useQuery({
    queryKey: ['reports', 'daily-summary', 7],
    queryFn: () => api.getReportDailySummary(7),
  });

  const {
    data: inventoryDashboard,
    isLoading: inventoryLoading,
    refetch: refetchInventory,
  } = useQuery({
    queryKey: ['inventory-dashboard'],
    queryFn: api.getInventoryDashboard,
    retry: false,
  });

  const { data: vulnDashboard } = useVulnerabilityDashboard();

  // Drill-down queries
  const { data: complianceNodes = [], isLoading: complianceNodesLoading } =
    useComplianceCategoryNodes(selectedCompliance);
  const { data: softwareNodes = [], isLoading: softwareNodesLoading } = useOutdatedSoftwareNodes(
    selectedSoftware?.name ?? null,
    selectedSoftware?.softwareType
  );
  const { data: patchAgeNodes = [], isLoading: patchAgeNodesLoading } =
    usePatchAgeBucketNodes(selectedPatchAgeBucket);

  // Fleet-wide stats. Prefer the server-side aggregates (accurate regardless
  // of fleet size); fall back to counting the loaded node sample when the
  // stats endpoint is unavailable (e.g. PuppetDB not configured).
  const stats = useMemo(() => {
    const statusCounts = {
      changed: 0,
      unchanged: 0,
      failed: 0,
      unreported: 0,
    };

    const healthCounts = {
      healthy: 0,
      warning: 0,
      critical: 0,
      unknown: 0,
    };

    if (nodeStats) {
      const byStatus = nodeStats.by_status ?? {};
      statusCounts.changed = byStatus.changed ?? 0;
      statusCounts.unchanged = byStatus.unchanged ?? 0;
      statusCounts.failed = byStatus.failed ?? 0;
      // Nodes with no latest_report_status are grouped under "unknown".
      statusCounts.unreported = byStatus.unknown ?? 0;

      const byHealth = nodeStats.by_health ?? {};
      healthCounts.healthy = byHealth.healthy ?? 0;
      healthCounts.warning = byHealth.warning ?? 0;
      healthCounts.critical = byHealth.critical ?? 0;
      healthCounts.unknown = byHealth.unknown ?? 0;

      return { statusCounts, healthCounts };
    }

    nodes.forEach((node) => {
      // Count by status
      const status = node.latest_report_status;
      if (status === 'changed') statusCounts.changed++;
      else if (status === 'unchanged') statusCounts.unchanged++;
      else if (status === 'failed') statusCounts.failed++;
      else statusCounts.unreported++;

      // Count by health
      const health = getNodeHealth(node);
      healthCounts[health]++;
    });

    return { statusCounts, healthCounts };
  }, [nodes, nodeStats]);

  // Filter nodes for search
  const filteredNodes = useMemo(() => {
    let result = nodes;

    // Apply search filter
    if (searchQuery.trim()) {
      const query = searchQuery.toLowerCase();
      result = result.filter(
        (node) =>
          node.certname.toLowerCase().includes(query) ||
          node.catalog_environment?.toLowerCase().includes(query)
      );
    }

    // Apply status filter
    if (statusFilter !== 'all') {
      result = result.filter((node) => {
        if (statusFilter === 'unreported') {
          return !node.latest_report_status;
        }
        return node.latest_report_status === statusFilter;
      });
    }

    return result;
  }, [nodes, searchQuery, statusFilter]);

  // Build chart data
  const statusData = [
    { name: 'Changed', value: stats.statusCounts.changed, color: COLORS.changed },
    { name: 'Unchanged', value: stats.statusCounts.unchanged, color: COLORS.unchanged },
    { name: 'Failed', value: stats.statusCounts.failed, color: COLORS.failed },
    { name: 'Unreported', value: stats.statusCounts.unreported, color: COLORS.unreported },
  ];

  // Trend data comes straight from the backend's daily summary. The API
  // already returns one row per day for the requested window (with zeroes
  // for days that have no recorded activity), so we just project the day-
  // of-week label and keep the counts we want to plot.
  const trendData = useMemo(() => {
    const dayNames = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];
    return dailySummary.map((row) => {
      // `row.date` is a UTC YYYY-MM-DD string. Parsing as local would shift
      // by the local TZ offset; appending T00:00:00Z keeps the label aligned
      // with the day the backend aggregated.
      const d = new Date(`${row.date}T00:00:00Z`);
      return {
        date: dayNames[d.getUTCDay()],
        changed: row.changed,
        failed: row.failed,
      };
    });
  }, [dailySummary]);

  const statsCards = [
    {
      name: 'Total Nodes',
      category: null as NodeCategory | null,
      value: nodeStats?.total ?? nodes.length,
      icon: Server,
      color: 'text-primary-600',
      bg: 'bg-primary-50',
    },
    {
      name: 'Healthy',
      category: 'healthy' as NodeCategory | null,
      value: stats.healthCounts.healthy,
      icon: CheckCircle,
      color: 'text-success-500',
      bg: 'bg-success-50',
    },
    {
      name: 'Failed',
      category: 'failed' as NodeCategory | null,
      value: stats.statusCounts.failed,
      icon: XCircle,
      color: 'text-danger-500',
      bg: 'bg-danger-50',
    },
    {
      name: 'Warning',
      category: 'warning' as NodeCategory | null,
      value: stats.healthCounts.warning + stats.healthCounts.critical,
      icon: Clock,
      color: 'text-orange-500',
      bg: 'bg-orange-50',
    },
    {
      name: 'Unreported',
      category: 'unreported' as NodeCategory | null,
      value: stats.healthCounts.unknown,
      icon: AlertCircle,
      color: 'text-warning-500',
      bg: 'bg-warning-50',
    },
  ];

  const inventorySummary = inventoryDashboard?.summary;
  const inventoryComplianceData = inventoryDashboard?.update_compliance ?? [];
  const patchAgeData = inventoryDashboard?.patch_age_buckets ?? [];
  const platformDistribution = inventoryDashboard?.platform_distribution ?? [];
  const osDistribution = inventoryDashboard?.os_distribution ?? [];
  const topOutdatedSoftware = inventoryDashboard?.top_outdated_software ?? [];

  const inventoryStatsCards = [
    {
      name: 'Inventory Coverage',
      value: inventorySummary?.nodes_with_inventory ?? 0,
      subtitle: `${inventorySummary?.total_nodes ?? 0} reporting nodes`,
      icon: Server,
      color: 'text-primary-600',
      bg: 'bg-primary-50',
      drilldown: null as string | null,
    },
    {
      name: 'Outdated Nodes',
      value: inventorySummary?.outdated_nodes ?? 0,
      subtitle: `${inventorySummary?.outdated_packages ?? 0} packages, ${inventorySummary?.outdated_applications ?? 0} apps`,
      icon: AlertCircle,
      color: 'text-warning-500',
      bg: 'bg-warning-50',
      drilldown: 'outdated' as string | null,
    },
    {
      name: 'Stale Inventory',
      value: inventorySummary?.stale_nodes ?? 0,
      subtitle: 'Needs a fresh submission',
      icon: Clock,
      color: 'text-danger-500',
      bg: 'bg-danger-50',
      drilldown: 'stale' as string | null,
    },
    {
      name: 'Up To Date',
      value: inventoryComplianceData.find((entry) => entry.label === 'Compliant')?.value ?? 0,
      subtitle: 'Fresh nodes with no detected drift',
      icon: CheckCircle,
      color: 'text-success-500',
      bg: 'bg-success-50',
      drilldown: 'compliant' as string | null,
    },
  ];

  const isLoading = nodesLoading || reportsLoading || inventoryLoading;

  const handleRefresh = () => {
    refetchNodes();
    refetchNodeStats();
    refetchReports();
    refetchDailySummary();
    refetchInventory();
  };

  if (isLoading) {
    return (
      <div className="flex items-center justify-center h-64">
        <div className="animate-spin rounded-full h-8 w-8 border-b-2 border-primary-600" />
      </div>
    );
  }

  return (
    <div>
      {/* Header with Search and Refresh */}
      <div className="flex flex-col sm:flex-row sm:items-center sm:justify-between gap-4 mb-8">
        <h1 className="text-2xl font-bold text-gray-900">Dashboard</h1>

        <div className="flex items-center gap-3">
          {/* Quick Search */}
          <div className="relative">
            <div className="absolute inset-y-0 left-0 pl-3 flex items-center pointer-events-none">
              <Search className="h-4 w-4 text-gray-400" />
            </div>
            <input
              type="text"
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              placeholder="Search nodes..."
              className="block w-full sm:w-64 pl-10 pr-3 py-2 border border-gray-300 rounded-lg text-sm focus:ring-2 focus:ring-primary-500 focus:border-primary-500"
            />
          </div>

          {/* Status Filter */}
          <div className="relative">
            <div className="absolute inset-y-0 left-0 pl-3 flex items-center pointer-events-none">
              <Filter className="h-4 w-4 text-gray-400" />
            </div>
            <select
              value={statusFilter}
              onChange={(e) => setStatusFilter(e.target.value)}
              className="block w-full pl-10 pr-8 py-2 border border-gray-300 rounded-lg text-sm focus:ring-2 focus:ring-primary-500 focus:border-primary-500 bg-white"
            >
              <option value="all">All Status</option>
              <option value="changed">Changed</option>
              <option value="unchanged">Unchanged</option>
              <option value="failed">Failed</option>
              <option value="unreported">Unreported</option>
            </select>
          </div>

          {/* Refresh Button */}
          <button
            onClick={handleRefresh}
            className="p-2 text-gray-400 hover:text-gray-600 hover:bg-gray-100 rounded-lg transition-colors"
            title="Refresh data"
          >
            <RefreshCw className="h-5 w-5" />
          </button>
        </div>
      </div>

      {/* Stats Grid */}
      <div className="grid grid-cols-1 md:grid-cols-3 lg:grid-cols-5 gap-4 mb-8">
        {statsCards.map((stat) => (
          <div
            key={stat.name}
            className={`card transition-all ${stat.category ? 'cursor-pointer hover:shadow-md hover:ring-1 hover:ring-primary-200' : ''}`}
            onClick={() =>
              stat.category && stat.value > 0 && setSelectedNodeCategory(stat.category)
            }
            role={stat.category ? 'button' : undefined}
          >
            <div className="flex items-center">
              <div className={`p-3 rounded-lg ${stat.bg}`}>
                <stat.icon className={`w-6 h-6 ${stat.color}`} />
              </div>
              <div className="ml-4">
                <p className="text-sm font-medium text-gray-500">{stat.name}</p>
                <p className="text-2xl font-bold text-gray-900">{stat.value}</p>
              </div>
            </div>
          </div>
        ))}
      </div>

      {/* Main Content Grid */}
      <div className="grid grid-cols-1 lg:grid-cols-3 gap-6 mb-8">
        {/* Status Distribution Chart */}
        <div className="card">
          <h2 className="text-lg font-semibold text-gray-900 mb-4">Node Status Distribution</h2>
          <div className="h-64">
            <ResponsiveContainer width="100%" height="100%">
              <PieChart>
                <Pie
                  data={statusData}
                  cx="50%"
                  cy="50%"
                  innerRadius={60}
                  outerRadius={80}
                  paddingAngle={5}
                  dataKey="value"
                >
                  {statusData.map((entry, index) => (
                    <Cell key={`cell-${index}`} fill={entry.color} />
                  ))}
                </Pie>
                <Tooltip />
                <Legend />
              </PieChart>
            </ResponsiveContainer>
          </div>
        </div>

        {/* Activity Trend Chart */}
        <div className="card lg:col-span-2">
          <h2 className="text-lg font-semibold text-gray-900 mb-4">Weekly Activity Trend</h2>
          <div className="h-64">
            <ResponsiveContainer width="100%" height="100%">
              <LineChart data={trendData}>
                <CartesianGrid strokeDasharray="3 3" />
                <XAxis dataKey="date" />
                <YAxis />
                <Tooltip />
                <Legend />
                <Line
                  type="monotone"
                  dataKey="changed"
                  stroke={COLORS.changed}
                  name="Changed"
                  strokeWidth={2}
                />
                <Line
                  type="monotone"
                  dataKey="failed"
                  stroke={COLORS.failed}
                  name="Failed"
                  strokeWidth={2}
                />
              </LineChart>
            </ResponsiveContainer>
          </div>
        </div>
      </div>

      <div className="mb-8">
        <div className="flex items-center justify-between mb-4">
          <h2 className="text-lg font-semibold text-gray-900">Inventory Compliance</h2>
          <p className="text-sm text-gray-500">
            {inventorySummary
              ? `Generated ${formatTimeAgo(inventorySummary.generated_at)}`
              : 'No inventory analytics yet'}
          </p>
        </div>

        <div className="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-4 gap-6 mb-6">
          {inventoryStatsCards.map((stat) => (
            <div
              key={stat.name}
              className={`card transition-all ${stat.drilldown ? 'cursor-pointer hover:shadow-md hover:ring-1 hover:ring-primary-200' : ''}`}
              onClick={() =>
                stat.drilldown && stat.value > 0 && setSelectedCompliance(stat.drilldown)
              }
            >
              <div className="flex items-center">
                <div className={`p-3 rounded-lg ${stat.bg}`}>
                  <stat.icon className={`w-6 h-6 ${stat.color}`} />
                </div>
                <div className="ml-4 flex-1">
                  <p className="text-sm font-medium text-gray-500">{stat.name}</p>
                  <p className="text-2xl font-bold text-gray-900">{stat.value}</p>
                  <p className="text-xs text-gray-500 mt-1">{stat.subtitle}</p>
                </div>
                {stat.drilldown && stat.value > 0 && (
                  <ExternalLink className="w-4 h-4 text-gray-400" />
                )}
              </div>
            </div>
          ))}
        </div>

        <div className="grid grid-cols-1 xl:grid-cols-3 gap-6 mb-6">
          <div className="card">
            <h3 className="text-lg font-semibold text-gray-900 mb-4">Update Compliance</h3>
            <div className="h-64">
              <ResponsiveContainer width="100%" height="100%">
                <PieChart>
                  <Pie
                    data={inventoryComplianceData}
                    cx="50%"
                    cy="50%"
                    innerRadius={60}
                    outerRadius={80}
                    paddingAngle={5}
                    dataKey="value"
                    className="cursor-pointer"
                    onClick={(_data) => {
                      const data = _data as unknown as { label?: string; value?: number };
                      const category = data?.label?.toLowerCase();
                      if (category && (data?.value ?? 0) > 0) {
                        setSelectedCompliance(
                          category === 'compliant'
                            ? 'compliant'
                            : category === 'outdated'
                              ? 'outdated'
                              : 'stale'
                        );
                      }
                    }}
                  >
                    {inventoryComplianceData.map((entry, index) => (
                      <Cell
                        key={`inventory-compliance-${index}`}
                        fill={
                          entry.label === 'Compliant'
                            ? '#22c55e'
                            : entry.label === 'Outdated'
                              ? '#f59e0b'
                              : '#ef4444'
                        }
                        className="cursor-pointer"
                      />
                    ))}
                  </Pie>
                  <Tooltip />
                  <Legend />
                </PieChart>
              </ResponsiveContainer>
            </div>
          </div>

          <div className="card xl:col-span-2">
            <h3 className="text-lg font-semibold text-gray-900 mb-4">Patch Age</h3>
            <div className="h-64">
              <ResponsiveContainer width="100%" height="100%">
                <BarChart data={patchAgeData}>
                  <CartesianGrid strokeDasharray="3 3" />
                  <XAxis dataKey="label" />
                  <YAxis allowDecimals={false} />
                  <Tooltip />
                  <Bar
                    dataKey="value"
                    fill="#3b82f6"
                    radius={[6, 6, 0, 0]}
                    cursor="pointer"
                    onClick={(data) => {
                      const entry = data as unknown as { label?: string; value?: number };
                      if (entry?.label && (entry.value ?? 0) > 0) {
                        setSelectedPatchAgeBucket(entry.label);
                      }
                    }}
                  />
                </BarChart>
              </ResponsiveContainer>
            </div>
          </div>
        </div>

        <div className="grid grid-cols-1 xl:grid-cols-3 gap-6">
          <div className="card">
            <h3 className="text-lg font-semibold text-gray-900 mb-4">Platform Distribution</h3>
            <div className="space-y-3">
              {platformDistribution.length === 0 ? (
                <p className="text-sm text-gray-500">No inventory distribution data available.</p>
              ) : (
                platformDistribution.map((entry) => (
                  <div key={entry.label}>
                    <div className="flex items-center justify-between text-sm mb-1">
                      <span className="text-gray-700">{entry.label}</span>
                      <span className="font-medium text-gray-900">{entry.value}</span>
                    </div>
                    <div className="h-2 rounded-full bg-gray-100 overflow-hidden">
                      <div
                        className="h-full rounded-full bg-primary-500"
                        style={{
                          width: `${inventorySummary?.total_nodes ? (entry.value / inventorySummary.total_nodes) * 100 : 0}%`,
                        }}
                      />
                    </div>
                  </div>
                ))
              )}
            </div>
          </div>

          <div className="card">
            <h3 className="text-lg font-semibold text-gray-900 mb-4">Top OS Versions</h3>
            <div className="space-y-3">
              {osDistribution.length === 0 ? (
                <p className="text-sm text-gray-500">No OS version data available.</p>
              ) : (
                osDistribution.map((entry) => (
                  <div key={entry.label} className="flex items-center justify-between gap-4">
                    <span className="text-sm text-gray-700">{entry.label}</span>
                    <span className="text-sm font-medium text-gray-900">{entry.value}</span>
                  </div>
                ))
              )}
            </div>
          </div>

          <div className="card">
            <h3 className="text-lg font-semibold text-gray-900 mb-4">Top Outdated Software</h3>
            <div className="space-y-3">
              {topOutdatedSoftware.length === 0 ? (
                <p className="text-sm text-gray-500">No outdated software detected.</p>
              ) : (
                topOutdatedSoftware.map((item) => (
                  <div
                    key={`${item.software_type}-${item.name}`}
                    className="flex items-center justify-between gap-4 cursor-pointer hover:bg-gray-50 rounded-lg px-2 py-1 -mx-2 transition-colors"
                    onClick={() =>
                      setSelectedSoftware({ name: item.name, softwareType: item.software_type })
                    }
                  >
                    <div>
                      <p className="text-sm font-medium text-gray-900">{item.name}</p>
                      <p className="text-xs uppercase tracking-wide text-gray-400">
                        {item.software_type}
                      </p>
                    </div>
                    <span className="text-sm font-medium text-primary-600 hover:underline">
                      {item.affected_nodes} nodes
                    </span>
                  </div>
                ))
              )}
            </div>
          </div>
        </div>
      </div>

      {/* Vulnerability Overview */}
      {vulnDashboard && vulnDashboard.total_cves_matched > 0 && (
        <div className="card border-l-4 border-l-red-500">
          <div className="flex items-center justify-between mb-4">
            <div className="flex items-center gap-2">
              <ShieldAlert className="w-5 h-5 text-red-500" />
              <h2 className="text-lg font-semibold text-gray-900">Vulnerability Overview</h2>
            </div>
            <Link
              to="/updates"
              className="text-sm text-primary-600 hover:text-primary-700 flex items-center gap-1"
            >
              View details <ArrowRight className="h-4 w-4" />
            </Link>
          </div>
          <div className="grid grid-cols-2 md:grid-cols-5 gap-4">
            <div className="text-center p-3 bg-gray-50 rounded-lg">
              <p className="text-2xl font-bold text-gray-900">{vulnDashboard.total_cves_matched}</p>
              <p className="text-xs text-gray-500">Total CVEs</p>
            </div>
            <div className="text-center p-3 bg-red-50 rounded-lg">
              <p className="text-2xl font-bold text-red-700">
                {vulnDashboard.severity_distribution.find((s) => s.severity === 'critical')
                  ?.count ?? 0}
              </p>
              <p className="text-xs text-red-600">Critical</p>
            </div>
            <div className="text-center p-3 bg-orange-50 rounded-lg">
              <p className="text-2xl font-bold text-orange-700">
                {vulnDashboard.severity_distribution.find((s) => s.severity === 'high')?.count ?? 0}
              </p>
              <p className="text-xs text-orange-600">High</p>
            </div>
            <div className="text-center p-3 bg-yellow-50 rounded-lg">
              <p className="text-2xl font-bold text-yellow-700">
                {vulnDashboard.severity_distribution.find((s) => s.severity === 'medium')?.count ??
                  0}
              </p>
              <p className="text-xs text-yellow-600">Medium</p>
            </div>
            <div className="text-center p-3 bg-red-50 rounded-lg">
              <p className="text-2xl font-bold text-red-700">{vulnDashboard.kev_count}</p>
              <p className="text-xs text-red-600">Known Exploited</p>
            </div>
          </div>
          {vulnDashboard.total_vulnerable_nodes > 0 && (
            <p className="text-sm text-gray-600 mt-3">
              {vulnDashboard.total_vulnerable_nodes}{' '}
              {vulnDashboard.total_vulnerable_nodes === 1 ? 'node' : 'nodes'} affected
            </p>
          )}
        </div>
      )}

      {/* Bottom Section: Node Health and Recent Activity */}
      <div className="grid grid-cols-1 lg:grid-cols-2 gap-6">
        {/* Node Health Status */}
        <div className="card">
          <div className="flex items-center justify-between mb-4">
            <h2 className="text-lg font-semibold text-gray-900">Node Health Status</h2>
            <Link
              to="/nodes"
              className="text-sm text-primary-600 hover:text-primary-700 flex items-center gap-1"
            >
              View all <ArrowRight className="h-4 w-4" />
            </Link>
          </div>

          {filteredNodes.length === 0 ? (
            <div className="text-center py-8 text-gray-500">
              <Server className="h-12 w-12 mx-auto mb-3 text-gray-300" />
              <p>No nodes found</p>
              {searchQuery && <p className="text-sm mt-1">Try adjusting your search criteria</p>}
            </div>
          ) : (
            <div className="space-y-3 max-h-80 overflow-y-auto">
              {filteredNodes.slice(0, 10).map((node) => {
                const health = getNodeHealth(node);
                return (
                  <Link
                    key={node.certname}
                    to={`/nodes/${encodeURIComponent(node.certname)}`}
                    className="flex items-center justify-between p-3 hover:bg-gray-50 rounded-lg transition-colors"
                  >
                    <div className="flex items-center gap-3">
                      <div className={`w-2.5 h-2.5 rounded-full ${getHealthColor(health)}`} />
                      <div>
                        <p className="font-medium text-gray-900 text-sm">{node.certname}</p>
                        <p className="text-xs text-gray-500">
                          {node.catalog_environment || 'production'}
                        </p>
                      </div>
                    </div>
                    <div className="text-right">
                      <p className="text-xs text-gray-500">
                        {formatTimeAgo(node.report_timestamp)}
                      </p>
                      <p className="text-xs capitalize text-gray-400">
                        {node.latest_report_status || 'unreported'}
                      </p>
                    </div>
                  </Link>
                );
              })}
              {filteredNodes.length > 10 && (
                <p className="text-center text-sm text-gray-500 pt-2">
                  +{filteredNodes.length - 10} more nodes
                </p>
              )}
            </div>
          )}
        </div>

        {/* Recent Activity Timeline */}
        <div className="card">
          <div className="flex items-center justify-between mb-4">
            <h2 className="text-lg font-semibold text-gray-900">Recent Activity</h2>
            <Link
              to="/reports"
              className="text-sm text-primary-600 hover:text-primary-700 flex items-center gap-1"
            >
              View all <ArrowRight className="h-4 w-4" />
            </Link>
          </div>

          {reports.length === 0 ? (
            <div className="text-center py-8 text-gray-500">
              <Activity className="h-12 w-12 mx-auto mb-3 text-gray-300" />
              <p>No recent activity</p>
            </div>
          ) : (
            <div className="space-y-4 max-h-80 overflow-y-auto">
              {reports.slice(0, 10).map((report) => (
                <div key={report.hash} className="flex gap-3">
                  <div className="flex-shrink-0 mt-1">
                    <div
                      className={`w-2 h-2 rounded-full ${
                        report.status === 'failed'
                          ? 'bg-danger-500'
                          : report.status === 'changed'
                            ? 'bg-success-500'
                            : 'bg-primary-500'
                      }`}
                    />
                  </div>
                  <div className="flex-1 min-w-0">
                    <div className="flex items-center justify-between">
                      <Link
                        to={`/nodes/${encodeURIComponent(report.certname)}`}
                        className="font-medium text-gray-900 text-sm hover:text-primary-600 truncate"
                      >
                        {report.certname}
                      </Link>
                      <span className="text-xs text-gray-500 flex items-center gap-1">
                        <Clock className="h-3 w-3" />
                        {formatTimeAgo(report.start_time)}
                      </span>
                    </div>
                    <p className="text-xs text-gray-500 mt-0.5">
                      <span
                        className={`capitalize ${
                          report.status === 'failed'
                            ? 'text-danger-600'
                            : report.status === 'changed'
                              ? 'text-success-600'
                              : 'text-primary-600'
                        }`}
                      >
                        {report.status}
                      </span>
                      {report.environment && ` in ${report.environment}`}
                      {report.metrics?.changes !== undefined && report.metrics.changes > 0 && (
                        <span> - {report.metrics.changes} changes</span>
                      )}
                    </p>
                  </div>
                </div>
              ))}
            </div>
          )}
        </div>
      </div>
      {/* Node Status Card Drill-Down Modal */}
      {selectedNodeCategory && (
        <div
          className="fixed inset-0 bg-black/50 flex items-center justify-center z-50"
          onClick={() => setSelectedNodeCategory(null)}
        >
          <div
            className="bg-white rounded-xl shadow-xl max-w-5xl w-full mx-4 max-h-[80vh] flex flex-col"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="flex items-center justify-between px-6 py-4 border-b">
              <h3 className="text-lg font-semibold text-gray-900">
                {selectedNodeCategory.charAt(0).toUpperCase() + selectedNodeCategory.slice(1)} Nodes
                {categoryData && (
                  <span className="ml-2 text-sm font-normal text-gray-500">
                    ({categoryData.total})
                  </span>
                )}
              </h3>
              <button
                onClick={() => setSelectedNodeCategory(null)}
                className="p-1 hover:bg-gray-100 rounded"
              >
                <X className="w-5 h-5" />
              </button>
            </div>
            <div className="overflow-y-auto p-6">
              {categoryLoading ? (
                <div className="flex items-center justify-center py-8">
                  <Loader2 className="w-6 h-6 animate-spin text-primary-600" />
                </div>
              ) : !categoryData || categoryData.nodes.length === 0 ? (
                <p className="text-center text-gray-500 py-8">No nodes in this category</p>
              ) : (
                <table className="min-w-full divide-y divide-gray-200">
                  <thead className="bg-gray-50">
                    <tr>
                      <th className="px-4 py-3 text-left text-xs font-medium text-gray-500 uppercase">
                        Node
                      </th>
                      <th className="px-4 py-3 text-left text-xs font-medium text-gray-500 uppercase">
                        Environment
                      </th>
                      <th className="px-4 py-3 text-left text-xs font-medium text-gray-500 uppercase">
                        Last Report
                      </th>
                      <th className="px-4 py-3 text-left text-xs font-medium text-gray-500 uppercase">
                        Why
                      </th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-gray-200">
                    {categoryData.nodes.map((node) => (
                      <tr key={node.certname} className="hover:bg-gray-50 align-top">
                        <td className="px-4 py-3">
                          <Link
                            to={`/nodes/${encodeURIComponent(node.certname)}`}
                            className="text-primary-600 hover:underline font-mono text-sm"
                            onClick={() => setSelectedNodeCategory(null)}
                          >
                            {node.certname}
                          </Link>
                        </td>
                        <td className="px-4 py-3 text-sm text-gray-500">
                          {node.environment || '-'}
                        </td>
                        <td className="px-4 py-3 text-sm text-gray-500 whitespace-nowrap">
                          {formatTimeAgo(node.report_timestamp)}
                        </td>
                        <td className="px-4 py-3 text-sm text-gray-700">
                          <p>{node.reason}</p>
                          {node.failures.length > 0 && (
                            <ul className="mt-2 space-y-1">
                              {node.failures.map((f, i) => (
                                <li
                                  key={`${f.resource}-${f.property ?? ''}-${i}`}
                                  className="text-xs text-danger-600 font-mono break-words"
                                >
                                  {f.resource}
                                  {f.property ? ` (${f.property})` : ''}
                                  {f.message ? `: ${f.message}` : ''}
                                </li>
                              ))}
                            </ul>
                          )}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </div>
          </div>
        </div>
      )}

      {/* Compliance Category Drill-Down Modal */}
      {selectedCompliance && (
        <div
          className="fixed inset-0 bg-black/50 flex items-center justify-center z-50"
          onClick={() => setSelectedCompliance(null)}
        >
          <div
            className="bg-white rounded-xl shadow-xl max-w-3xl w-full mx-4 max-h-[80vh] flex flex-col"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="flex items-center justify-between px-6 py-4 border-b">
              <h3 className="text-lg font-semibold text-gray-900">
                {selectedCompliance.charAt(0).toUpperCase() + selectedCompliance.slice(1)} Nodes
              </h3>
              <button
                onClick={() => setSelectedCompliance(null)}
                className="p-1 hover:bg-gray-100 rounded"
              >
                <X className="w-5 h-5" />
              </button>
            </div>
            <div className="overflow-y-auto p-6">
              {complianceNodesLoading ? (
                <div className="flex items-center justify-center py-8">
                  <Loader2 className="w-6 h-6 animate-spin text-primary-600" />
                </div>
              ) : complianceNodes.length === 0 ? (
                <p className="text-center text-gray-500 py-8">No nodes in this category</p>
              ) : (
                <table className="min-w-full divide-y divide-gray-200">
                  <thead className="bg-gray-50">
                    <tr>
                      <th className="px-4 py-3 text-left text-xs font-medium text-gray-500 uppercase">
                        Node
                      </th>
                      <th className="px-4 py-3 text-right text-xs font-medium text-gray-500 uppercase">
                        Outdated Pkgs
                      </th>
                      <th className="px-4 py-3 text-right text-xs font-medium text-gray-500 uppercase">
                        Outdated Apps
                      </th>
                      <th className="px-4 py-3 text-left text-xs font-medium text-gray-500 uppercase">
                        Last Checked
                      </th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-gray-200">
                    {complianceNodes.map((node) => (
                      <tr key={node.certname} className="hover:bg-gray-50">
                        <td className="px-4 py-3">
                          <Link
                            to={`/nodes/${encodeURIComponent(node.certname)}`}
                            className="text-primary-600 hover:underline font-mono text-sm"
                            onClick={() => setSelectedCompliance(null)}
                          >
                            {node.certname}
                          </Link>
                        </td>
                        <td className="px-4 py-3 text-sm text-right">
                          {node.outdated_packages > 0 ? (
                            <span className="text-orange-600 font-semibold">
                              {node.outdated_packages}
                            </span>
                          ) : (
                            <span className="text-green-600">0</span>
                          )}
                        </td>
                        <td className="px-4 py-3 text-sm text-right">
                          {node.outdated_applications > 0 ? (
                            <span className="text-orange-600 font-semibold">
                              {node.outdated_applications}
                            </span>
                          ) : (
                            <span className="text-green-600">0</span>
                          )}
                        </td>
                        <td className="px-4 py-3 text-sm text-gray-500">
                          {formatTimeAgo(node.checked_at)}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </div>
          </div>
        </div>
      )}

      {/* Outdated Software Drill-Down Modal */}
      {selectedSoftware && (
        <div
          className="fixed inset-0 bg-black/50 flex items-center justify-center z-50"
          onClick={() => setSelectedSoftware(null)}
        >
          <div
            className="bg-white rounded-xl shadow-xl max-w-2xl w-full mx-4 max-h-[80vh] flex flex-col"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="flex items-center justify-between px-6 py-4 border-b">
              <h3 className="text-lg font-semibold text-gray-900">
                Nodes with outdated &ldquo;{selectedSoftware.name}&rdquo;
              </h3>
              <button
                onClick={() => setSelectedSoftware(null)}
                className="p-1 hover:bg-gray-100 rounded"
              >
                <X className="w-5 h-5" />
              </button>
            </div>
            <div className="overflow-y-auto p-6">
              {softwareNodesLoading ? (
                <div className="flex items-center justify-center py-8">
                  <Loader2 className="w-6 h-6 animate-spin text-primary-600" />
                </div>
              ) : softwareNodes.length === 0 ? (
                <p className="text-center text-gray-500 py-8">No affected nodes found</p>
              ) : (
                <table className="min-w-full divide-y divide-gray-200">
                  <thead className="bg-gray-50">
                    <tr>
                      <th className="px-4 py-3 text-left text-xs font-medium text-gray-500 uppercase">
                        Node
                      </th>
                      <th className="px-4 py-3 text-left text-xs font-medium text-gray-500 uppercase">
                        Installed
                      </th>
                      <th className="px-4 py-3 text-left text-xs font-medium text-gray-500 uppercase">
                        Latest
                      </th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-gray-200">
                    {softwareNodes.map((node) => (
                      <tr key={node.certname} className="hover:bg-gray-50">
                        <td className="px-4 py-3">
                          <Link
                            to={`/nodes/${encodeURIComponent(node.certname)}`}
                            className="text-primary-600 hover:underline font-mono text-sm"
                            onClick={() => setSelectedSoftware(null)}
                          >
                            {node.certname}
                          </Link>
                        </td>
                        <td className="px-4 py-3 text-sm font-mono text-red-600">
                          {node.installed_version}
                        </td>
                        <td className="px-4 py-3 text-sm font-mono text-green-600">
                          {node.latest_version}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </div>
          </div>
        </div>
      )}

      {/* Plugin dashboard widgets */}
      <PluginWidgets />

      {/* Patch Age Drill-Down Modal */}
      {selectedPatchAgeBucket && (
        <div
          className="fixed inset-0 bg-black/50 flex items-center justify-center z-50"
          onClick={() => setSelectedPatchAgeBucket(null)}
        >
          <div
            className="bg-white rounded-xl shadow-xl max-w-2xl w-full mx-4 max-h-[80vh] flex flex-col"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="flex items-center justify-between px-6 py-4 border-b">
              <h3 className="text-lg font-semibold text-gray-900">
                {selectedPatchAgeBucket === 'Unknown'
                  ? 'Nodes with unknown patch age'
                  : `Nodes last patched ${selectedPatchAgeBucket}`}
              </h3>
              <button
                onClick={() => setSelectedPatchAgeBucket(null)}
                className="p-1 hover:bg-gray-100 rounded"
              >
                <X className="w-5 h-5" />
              </button>
            </div>
            <div className="overflow-y-auto p-6">
              {patchAgeNodesLoading ? (
                <div className="flex items-center justify-center py-8">
                  <Loader2 className="w-6 h-6 animate-spin text-primary-600" />
                </div>
              ) : patchAgeNodes.length === 0 ? (
                <p className="text-center text-gray-500 py-8">No nodes in this bucket</p>
              ) : (
                <table className="min-w-full divide-y divide-gray-200">
                  <thead className="bg-gray-50">
                    <tr>
                      <th className="px-4 py-3 text-left text-xs font-medium text-gray-500 uppercase">
                        Node
                      </th>
                      <th className="px-4 py-3 text-right text-xs font-medium text-gray-500 uppercase">
                        Age
                      </th>
                      <th className="px-4 py-3 text-left text-xs font-medium text-gray-500 uppercase">
                        Last Patched
                      </th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-gray-200">
                    {patchAgeNodes.map((node) => (
                      <tr key={node.certname} className="hover:bg-gray-50">
                        <td className="px-4 py-3">
                          <Link
                            to={`/nodes/${encodeURIComponent(node.certname)}`}
                            className="text-primary-600 hover:underline font-mono text-sm"
                            onClick={() => setSelectedPatchAgeBucket(null)}
                          >
                            {node.certname}
                          </Link>
                        </td>
                        <td className="px-4 py-3 text-sm text-right text-gray-700">
                          {node.age_days === null ? '—' : `${node.age_days}d`}
                        </td>
                        <td className="px-4 py-3 text-sm text-gray-500">
                          {formatTimeAgo(node.last_patched_at)}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

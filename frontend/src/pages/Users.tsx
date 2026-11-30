import { useState } from 'react';
import { useQuery, useMutation, useQueryClient } from '@tanstack/react-query';
import {
  Plus,
  User,
  Shield,
  Trash2,
  Mail,
  ChevronRight,
  X,
  Loader2,
  Key,
  Globe,
  BookUser,
  Lock,
  Pencil,
} from 'lucide-react';
import clsx from 'clsx';
import { api } from '../services/api';
import PluginSlot from '../components/plugins/PluginSlot';
import type { Role, AuthProvider, UpdateUserRequest } from '../types';

interface UserData {
  id: string;
  username: string;
  email: string;
  role: string;
  auth_provider?: AuthProvider;
  roles?: Array<{ id: string; name: string; display_name: string }>;
  /** Directory that owns username, e-mail and password: shown read-only. */
  directory_id?: string | null;
  active?: boolean;
  mfa_factors?: string[];
  force_password_change?: boolean;
  created_at: string;
}

function mfaKindLabel(kind: string): string {
  if (kind === 'totp') return 'Authenticator app';
  if (kind === 'webauthn') return 'Security key (FIDO)';
  return kind.includes(':') ? kind.split(':').pop()! : kind;
}

export default function Users() {
  const [isCreateOpen, setIsCreateOpen] = useState(false);
  const [selectedUser, setSelectedUser] = useState<UserData | null>(null);
  const [newUsername, setNewUsername] = useState('');
  const [newEmail, setNewEmail] = useState('');
  const [newPassword, setNewPassword] = useState('');
  const [newAuthProvider, setNewAuthProvider] = useState<AuthProvider>('local');
  const [newExternalId, setNewExternalId] = useState('');
  const [pendingRoleChanges, setPendingRoleChanges] = useState<Set<string>>(new Set());
  const [isEditing, setIsEditing] = useState(false);
  const [editUsername, setEditUsername] = useState('');
  const [editEmail, setEditEmail] = useState('');
  const [editPassword, setEditPassword] = useState('');
  const [editForceChange, setEditForceChange] = useState(false);
  const [editError, setEditError] = useState<string | null>(null);
  const queryClient = useQueryClient();

  const { data: users = [], isLoading } = useQuery({
    queryKey: ['users'],
    queryFn: api.getUsers,
  });

  const { data: roles = [] } = useQuery({
    queryKey: ['roles'],
    queryFn: api.getRoles,
  });

  const createMutation = useMutation({
    mutationFn: api.createUser,
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['users'] });
      setIsCreateOpen(false);
      resetForm();
    },
  });

  const deleteMutation = useMutation({
    mutationFn: api.deleteUser,
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['users'] });
      setSelectedUser(null);
    },
  });

  const assignRolesMutation = useMutation({
    mutationFn: ({ userId, roleIds }: { userId: string; roleIds: string[] }) =>
      api.assignUserRoles(userId, roleIds),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['users'] });
      setPendingRoleChanges(new Set());
      // Refresh selected user
      if (selectedUser) {
        api.getUser(selectedUser.id).then((user) => {
          if (user) setSelectedUser(user as UserData);
        });
      }
    },
  });

  const updateMutation = useMutation({
    mutationFn: ({ userId, data }: { userId: string; data: UpdateUserRequest }) =>
      api.updateUser(userId, data),
    onSuccess: (user) => {
      queryClient.invalidateQueries({ queryKey: ['users'] });
      setSelectedUser((prev) => (prev ? { ...prev, ...(user as UserData) } : prev));
      setIsEditing(false);
      setEditError(null);
    },
    onError: (err: unknown) => {
      const e = err as { response?: { data?: { message?: string } }; message?: string };
      setEditError(e.response?.data?.message || e.message || 'Failed to update user');
    },
  });

  const [mfaKind, setMfaKind] = useState<'totp' | 'webauthn'>('totp');
  const [mfaNotice, setMfaNotice] = useState<string | null>(null);
  const requireMfaMutation = useMutation({
    mutationFn: ({ userId, kind }: { userId: string; kind: 'totp' | 'webauthn' }) =>
      api.requireUserMfa(userId, kind),
    onSuccess: (res) => {
      setEditError(null);
      setMfaNotice(
        `Enrollment required. The user must set up ${mfaKindLabel(res.kind)} at their next sign-in (any provider, including SSO) and cannot use the application until they do.${res.sessions_ended > 0 ? ' Their open sessions were ended.' : ''}`
      );
      queryClient.invalidateQueries({ queryKey: ['users'] });
    },
    onError: (err: unknown) => {
      const e = err as { response?: { data?: { message?: string } }; message?: string };
      setMfaNotice(null);
      setEditError(e.response?.data?.message || e.message || 'Failed to request MFA enrollment');
    },
  });

  const startEditing = () => {
    if (!selectedUser) return;
    setEditUsername(selectedUser.username);
    setEditEmail(selectedUser.email);
    setEditPassword('');
    setEditForceChange(!!selectedUser.force_password_change);
    setEditError(null);
    setMfaNotice(null);
    setIsEditing(true);
  };

  const handleSaveDetails = (e: React.FormEvent) => {
    e.preventDefault();
    if (!selectedUser) return;
    const data: UpdateUserRequest = {};
    if (editUsername.trim() !== selectedUser.username) data.username = editUsername.trim();
    if (editEmail.trim() !== selectedUser.email) data.email = editEmail.trim();
    if (editPassword) data.password = editPassword;
    if (editForceChange !== !!selectedUser.force_password_change || editPassword) {
      data.force_password_change = editForceChange;
    }
    if (Object.keys(data).length === 0) {
      setIsEditing(false);
      return;
    }
    updateMutation.mutate({ userId: selectedUser.id, data });
  };

  const resetForm = () => {
    setNewUsername('');
    setNewEmail('');
    setNewPassword('');
    setNewAuthProvider('local');
    setNewExternalId('');
  };

  const handleCreate = (e: React.FormEvent) => {
    e.preventDefault();
    const request: {
      username: string;
      email: string;
      password?: string;
      auth_provider: AuthProvider;
      external_id?: string;
    } = {
      username: newUsername,
      email: newEmail,
      auth_provider: newAuthProvider,
    };

    // Only include password for local or both auth types
    if (newAuthProvider === 'local' || newAuthProvider === 'both') {
      request.password = newPassword;
    }

    // Include external_id for SAML users (default to email if not provided)
    if (newAuthProvider === 'saml' || newAuthProvider === 'both') {
      request.external_id = newExternalId || newEmail;
    }

    createMutation.mutate(request);
  };

  const handleSelectUser = (user: UserData) => {
    setSelectedUser(user);
    setPendingRoleChanges(new Set());
    setIsEditing(false);
    setEditError(null);
  };

  const handleRoleToggle = (roleId: string) => {
    const newPending = new Set(pendingRoleChanges);
    if (newPending.has(roleId)) {
      newPending.delete(roleId);
    } else {
      newPending.add(roleId);
    }
    setPendingRoleChanges(newPending);
  };

  const getEffectiveRoles = (): Set<string> => {
    if (!selectedUser) return new Set();

    const currentRoles = new Set(selectedUser.roles?.map((r) => r.id) || []);
    const effective = new Set(currentRoles);

    // Toggle pending changes
    pendingRoleChanges.forEach((roleId) => {
      if (currentRoles.has(roleId)) {
        effective.delete(roleId);
      } else {
        effective.add(roleId);
      }
    });

    return effective;
  };

  const handleSaveRoles = () => {
    if (!selectedUser || pendingRoleChanges.size === 0) return;

    const effectiveRoles = getEffectiveRoles();
    assignRolesMutation.mutate({
      userId: selectedUser.id,
      roleIds: Array.from(effectiveRoles),
    });
  };

  const hasRoleChanged = (roleId: string): boolean => {
    return pendingRoleChanges.has(roleId);
  };

  if (isLoading) {
    return (
      <div className="flex items-center justify-center h-64">
        <div className="animate-spin rounded-full h-8 w-8 border-b-2 border-primary-600" />
      </div>
    );
  }

  const effectiveRoles = getEffectiveRoles();

  return (
    <div>
      <div className="flex items-center justify-between mb-8">
        <div>
          <h1 className="text-2xl font-bold text-gray-900">Users</h1>
          <p className="text-gray-500 mt-1">Manage user accounts and role assignments</p>
        </div>
        <button onClick={() => setIsCreateOpen(true)} className="btn btn-primary flex items-center">
          <Plus className="w-4 h-4 mr-2" />
          New User
        </button>
      </div>

      {/* Create Modal */}
      {isCreateOpen && (
        <div className="fixed inset-0 bg-black bg-opacity-50 flex items-center justify-center z-50">
          <div className="bg-white rounded-lg p-6 w-full max-w-md">
            <h2 className="text-lg font-semibold mb-4">Create User</h2>
            <form onSubmit={handleCreate}>
              {/* Authentication Type Selection */}
              <div className="mb-4">
                <label className="label">Authentication Type</label>
                <div className="grid grid-cols-3 gap-2">
                  <button
                    type="button"
                    onClick={() => setNewAuthProvider('local')}
                    className={clsx(
                      'p-3 rounded-lg border-2 text-center transition-all',
                      newAuthProvider === 'local'
                        ? 'border-primary-500 bg-primary-50 text-primary-700'
                        : 'border-gray-200 hover:border-gray-300'
                    )}
                  >
                    <Key className="w-5 h-5 mx-auto mb-1" />
                    <span className="text-sm font-medium">Local</span>
                  </button>
                  <button
                    type="button"
                    onClick={() => setNewAuthProvider('saml')}
                    className={clsx(
                      'p-3 rounded-lg border-2 text-center transition-all',
                      newAuthProvider === 'saml'
                        ? 'border-primary-500 bg-primary-50 text-primary-700'
                        : 'border-gray-200 hover:border-gray-300'
                    )}
                  >
                    <Globe className="w-5 h-5 mx-auto mb-1" />
                    <span className="text-sm font-medium">SSO</span>
                  </button>
                  <button
                    type="button"
                    onClick={() => setNewAuthProvider('both')}
                    className={clsx(
                      'p-3 rounded-lg border-2 text-center transition-all',
                      newAuthProvider === 'both'
                        ? 'border-primary-500 bg-primary-50 text-primary-700'
                        : 'border-gray-200 hover:border-gray-300'
                    )}
                  >
                    <div className="flex justify-center gap-1 mb-1">
                      <Key className="w-4 h-4" />
                      <Globe className="w-4 h-4" />
                    </div>
                    <span className="text-sm font-medium">Both</span>
                  </button>
                </div>
                <p className="text-xs text-gray-500 mt-1">
                  {newAuthProvider === 'local' &&
                    'User will authenticate with username and password'}
                  {newAuthProvider === 'saml' &&
                    'User will authenticate via SSO only (no password required)'}
                  {newAuthProvider === 'both' &&
                    'User can use either password or SSO to authenticate'}
                </p>
              </div>

              <div className="mb-4">
                <label className="label">Username</label>
                <input
                  type="text"
                  value={newUsername}
                  onChange={(e) => setNewUsername(e.target.value)}
                  className="input"
                  required
                  minLength={3}
                />
              </div>
              <div className="mb-4">
                <label className="label">Email</label>
                <input
                  type="email"
                  value={newEmail}
                  onChange={(e) => setNewEmail(e.target.value)}
                  className="input"
                  required
                  placeholder="user@example.com"
                />
              </div>

              {/* Password field - only for local or both auth types */}
              {(newAuthProvider === 'local' || newAuthProvider === 'both') && (
                <div className="mb-4">
                  <label className="label">Password</label>
                  <input
                    type="password"
                    value={newPassword}
                    onChange={(e) => setNewPassword(e.target.value)}
                    className="input"
                    required
                    minLength={8}
                  />
                  <p className="text-xs text-gray-500 mt-1">Minimum 8 characters</p>
                </div>
              )}

              {/* External ID field - for SAML users */}
              {(newAuthProvider === 'saml' || newAuthProvider === 'both') && (
                <div className="mb-4">
                  <label className="label">
                    External ID (SSO Identifier)
                    <span className="text-gray-400 font-normal ml-1">- optional</span>
                  </label>
                  <input
                    type="text"
                    value={newExternalId}
                    onChange={(e) => setNewExternalId(e.target.value)}
                    className="input"
                    placeholder={newEmail || 'user@example.com'}
                  />
                  <p className="text-xs text-gray-500 mt-1">
                    The identifier sent by the SSO provider (usually email). Defaults to email if
                    not specified.
                  </p>
                </div>
              )}

              <div className="flex justify-end gap-3 mt-6">
                <button
                  type="button"
                  onClick={() => {
                    setIsCreateOpen(false);
                    resetForm();
                  }}
                  className="btn btn-secondary"
                >
                  Cancel
                </button>
                <button
                  type="submit"
                  disabled={createMutation.isPending}
                  className="btn btn-primary"
                >
                  {createMutation.isPending ? 'Creating...' : 'Create'}
                </button>
              </div>
            </form>
          </div>
        </div>
      )}

      {/* Users Table */}
      <div className="card p-0 overflow-hidden">
        <table className="min-w-full divide-y divide-gray-200">
          <thead className="bg-gray-50">
            <tr>
              <th className="px-6 py-3 text-left text-xs font-medium text-gray-500 uppercase tracking-wider">
                User
              </th>
              <th className="px-6 py-3 text-left text-xs font-medium text-gray-500 uppercase tracking-wider">
                Email
              </th>
              <th className="px-6 py-3 text-left text-xs font-medium text-gray-500 uppercase tracking-wider">
                Auth
              </th>
              <th className="px-6 py-3 text-left text-xs font-medium text-gray-500 uppercase tracking-wider">
                MFA
              </th>
              <th className="px-6 py-3 text-left text-xs font-medium text-gray-500 uppercase tracking-wider">
                Roles
              </th>
              <th className="px-6 py-3 text-left text-xs font-medium text-gray-500 uppercase tracking-wider">
                Created
              </th>
              <th className="px-6 py-3"></th>
            </tr>
          </thead>
          <tbody className="bg-white divide-y divide-gray-200">
            {users.map((user: UserData) => (
              <tr
                key={user.id}
                className={clsx(
                  'hover:bg-gray-50 cursor-pointer',
                  selectedUser?.id === user.id && 'bg-primary-50'
                )}
                onClick={() => handleSelectUser(user)}
              >
                <td className="px-6 py-4 whitespace-nowrap">
                  <div className="flex items-center">
                    <div className="w-8 h-8 rounded-full bg-primary-100 flex items-center justify-center mr-3">
                      <User className="w-4 h-4 text-primary-600" />
                    </div>
                    <span className="font-medium text-gray-900">{user.username}</span>
                    {user.active === false && (
                      <span className="ml-2 inline-flex px-2 py-0.5 rounded-full text-xs font-medium bg-red-100 text-red-700">
                        Deactivated
                      </span>
                    )}
                  </div>
                </td>
                <td className="px-6 py-4 whitespace-nowrap">
                  <div className="flex items-center text-gray-500">
                    <Mail className="w-4 h-4 mr-2" />
                    {user.email}
                  </div>
                </td>
                <td className="px-6 py-4 whitespace-nowrap">
                  {user.directory_id ? (
                    <span
                      className="inline-flex items-center px-2 py-1 rounded-full text-xs font-medium bg-teal-100 text-teal-700"
                      title="Identity managed by a directory"
                    >
                      <BookUser className="w-3 h-3 mr-1" />
                      {user.directory_id}
                    </span>
                  ) : (
                    <span
                      className={clsx(
                        'inline-flex items-center px-2 py-1 rounded-full text-xs font-medium',
                        user.auth_provider === 'local' && 'bg-gray-100 text-gray-700',
                        user.auth_provider === 'saml' && 'bg-blue-100 text-blue-700',
                        user.auth_provider === 'both' && 'bg-purple-100 text-purple-700',
                        !user.auth_provider && 'bg-gray-100 text-gray-700'
                      )}
                    >
                      {user.auth_provider === 'local' && <Key className="w-3 h-3 mr-1" />}
                      {user.auth_provider === 'saml' && <Globe className="w-3 h-3 mr-1" />}
                      {user.auth_provider === 'both' && (
                        <>
                          <Key className="w-3 h-3" />
                          <Globe className="w-3 h-3 mr-1" />
                        </>
                      )}
                      {!user.auth_provider && <Key className="w-3 h-3 mr-1" />}
                      {user.auth_provider === 'local' && 'Local'}
                      {user.auth_provider === 'saml' && 'SSO'}
                      {user.auth_provider === 'both' && 'Both'}
                      {!user.auth_provider && 'Local'}
                    </span>
                  )}
                </td>
                <td className="px-6 py-4 whitespace-nowrap">
                  <div className="flex items-center gap-1 flex-wrap">
                    {user.mfa_factors && user.mfa_factors.length > 0 ? (
                      user.mfa_factors.map((kind) => (
                        <span
                          key={kind}
                          className="inline-flex items-center px-2 py-1 rounded-full text-xs font-medium bg-green-100 text-green-700"
                        >
                          {mfaKindLabel(kind)}
                        </span>
                      ))
                    ) : (
                      <span className="text-xs text-gray-400">None</span>
                    )}
                  </div>
                </td>
                <td className="px-6 py-4 whitespace-nowrap">
                  <div className="flex items-center gap-2 flex-wrap">
                    {user.roles && user.roles.length > 0 ? (
                      user.roles.map((role) => (
                        <span
                          key={role.id}
                          className="inline-flex items-center px-2 py-1 rounded-full text-xs font-medium bg-primary-100 text-primary-700"
                        >
                          <Shield className="w-3 h-3 mr-1" />
                          {role.display_name}
                        </span>
                      ))
                    ) : (
                      <span className="text-gray-400 text-sm">No roles</span>
                    )}
                  </div>
                </td>
                <td className="px-6 py-4 whitespace-nowrap text-sm text-gray-500">
                  {new Date(user.created_at).toLocaleDateString()}
                </td>
                <td className="px-6 py-4 whitespace-nowrap text-right">
                  <ChevronRight className="w-5 h-5 text-gray-400" />
                </td>
              </tr>
            ))}
          </tbody>
        </table>

        {users.length === 0 && (
          <div className="text-center py-12 text-gray-500">
            <User className="w-12 h-12 mx-auto mb-4 text-gray-300" />
            No users found
          </div>
        )}
      </div>

      {/* User Detail Sidebar */}
      {selectedUser && (
        <div className="fixed inset-y-0 right-0 w-96 bg-white shadow-xl z-50 border-l border-gray-200">
          <div className="h-full flex flex-col">
            <div className="p-6 border-b border-gray-200">
              <div className="flex items-center justify-between">
                <h2 className="text-lg font-semibold">User Details</h2>
                <button
                  onClick={() => {
                    setSelectedUser(null);
                    setPendingRoleChanges(new Set());
                    setIsEditing(false);
                  }}
                  className="text-gray-400 hover:text-gray-600"
                >
                  <X className="w-5 h-5" />
                </button>
              </div>
            </div>

            <div className="flex-1 overflow-y-auto p-6">
              {isEditing ? (
                <form
                  onSubmit={handleSaveDetails}
                  className="mb-6 space-y-4"
                  aria-label="Edit user"
                >
                  <div>
                    <label className="label" htmlFor="edit-username">
                      Username
                    </label>
                    <input
                      id="edit-username"
                      className="input"
                      value={editUsername}
                      onChange={(e) => setEditUsername(e.target.value)}
                      required
                    />
                  </div>
                  <div>
                    <label className="label" htmlFor="edit-email">
                      E-mail
                    </label>
                    <input
                      id="edit-email"
                      type="email"
                      className="input"
                      value={editEmail}
                      onChange={(e) => setEditEmail(e.target.value)}
                      required
                    />
                  </div>
                  {selectedUser.auth_provider !== 'saml' && (
                    <>
                      <div>
                        <label className="label" htmlFor="edit-password">
                          Temporary password
                        </label>
                        <input
                          id="edit-password"
                          type="password"
                          className="input"
                          autoComplete="new-password"
                          minLength={8}
                          placeholder="Leave empty to keep the current password"
                          value={editPassword}
                          onChange={(e) => {
                            setEditPassword(e.target.value);
                            if (e.target.value) setEditForceChange(true);
                          }}
                        />
                      </div>
                      <label className="flex items-start gap-2 text-sm text-gray-700">
                        <input
                          type="checkbox"
                          className="mt-1 rounded border-gray-300 text-primary-600 focus:ring-primary-500"
                          checked={editForceChange}
                          onChange={(e) => setEditForceChange(e.target.checked)}
                        />
                        <span>Require a password change at next login</span>
                      </label>
                    </>
                  )}
                  <div className="border-t pt-3">
                    <label className="label" htmlFor="edit-mfa-kind">
                      Second factor (MFA)
                    </label>
                    <p className="text-xs text-gray-500 mb-2">
                      Active:{' '}
                      {selectedUser.mfa_factors && selectedUser.mfa_factors.length > 0
                        ? selectedUser.mfa_factors.map(mfaKindLabel).join(', ')
                        : 'none'}
                      . The user sets the factor up at next login; you never see the secret.
                    </p>
                    <div className="flex gap-2">
                      <select
                        id="edit-mfa-kind"
                        className="input"
                        value={mfaKind}
                        onChange={(e) => setMfaKind(e.target.value as 'totp' | 'webauthn')}
                      >
                        <option value="totp">Authenticator app (TOTP)</option>
                        <option value="webauthn">Security key (FIDO)</option>
                      </select>
                      <button
                        type="button"
                        disabled={requireMfaMutation.isPending}
                        onClick={() =>
                          requireMfaMutation.mutate({ userId: selectedUser.id, kind: mfaKind })
                        }
                        className="btn btn-secondary text-sm whitespace-nowrap"
                      >
                        Require enrollment
                      </button>
                    </div>
                    {mfaNotice && <p className="text-sm text-green-700 mt-2">{mfaNotice}</p>}
                  </div>
                  {editError && (
                    <p role="alert" className="text-sm text-red-600">
                      {editError}
                    </p>
                  )}
                  <div className="flex justify-end gap-2">
                    <button
                      type="button"
                      onClick={() => setIsEditing(false)}
                      className="btn btn-secondary text-sm"
                    >
                      Cancel
                    </button>
                    <button
                      type="submit"
                      disabled={updateMutation.isPending}
                      className="btn btn-primary text-sm flex items-center"
                    >
                      {updateMutation.isPending && (
                        <Loader2 className="w-3 h-3 mr-1 animate-spin" />
                      )}
                      Save
                    </button>
                  </div>
                </form>
              ) : (
                <div className="text-center mb-6">
                  <div className="w-16 h-16 rounded-full bg-primary-100 flex items-center justify-center mx-auto mb-3">
                    <User className="w-8 h-8 text-primary-600" />
                  </div>
                  <h3 className="font-semibold text-gray-900">{selectedUser.username}</h3>
                  <p className="text-gray-500">{selectedUser.email}</p>
                  {selectedUser.force_password_change && (
                    <p className="mt-2 inline-block text-xs bg-amber-100 text-amber-800 px-2 py-1 rounded">
                      Password change required at next login
                    </p>
                  )}
                  {!selectedUser.directory_id && (
                    <div className="mt-3">
                      <button
                        type="button"
                        onClick={startEditing}
                        className="btn btn-secondary text-sm inline-flex items-center"
                      >
                        <Pencil className="w-3 h-3 mr-1" />
                        Edit
                      </button>
                    </div>
                  )}
                </div>
              )}

              {selectedUser.directory_id && (
                <div className="mb-6 p-3 rounded-lg bg-teal-50 border border-teal-200 text-sm text-teal-800 flex gap-2">
                  <Lock className="w-4 h-4 mt-0.5 flex-shrink-0" />
                  <span>
                    Username, e-mail and password are managed by the directory{' '}
                    <strong>{selectedUser.directory_id}</strong> and are read-only here. Roles from
                    group mappings are re-applied at every login and synchronization; roles assigned
                    here are kept.
                    {selectedUser.active === false &&
                      ' The account is deactivated until the directory enables it again.'}
                  </span>
                </div>
              )}

              <div className="space-y-4">
                <div className="flex items-center justify-between">
                  <label className="label mb-0">Assigned Roles</label>
                  {pendingRoleChanges.size > 0 && (
                    <div className="flex gap-2">
                      <button
                        onClick={() => setPendingRoleChanges(new Set())}
                        className="text-sm text-gray-500 hover:text-gray-700"
                      >
                        Cancel
                      </button>
                      <button
                        onClick={handleSaveRoles}
                        disabled={assignRolesMutation.isPending}
                        className="btn btn-primary text-sm flex items-center"
                      >
                        {assignRolesMutation.isPending && (
                          <Loader2 className="w-3 h-3 mr-1 animate-spin" />
                        )}
                        Save
                      </button>
                    </div>
                  )}
                </div>
                <div className="space-y-2">
                  {roles.map((role: Role) => {
                    const isAssigned = effectiveRoles.has(role.id);
                    const isChanged = hasRoleChanged(role.id);

                    return (
                      <label
                        key={role.id}
                        className={clsx(
                          'flex items-center p-3 rounded-lg cursor-pointer transition-all',
                          isAssigned
                            ? 'bg-primary-50 border border-primary-200'
                            : 'bg-gray-50 border border-gray-200 hover:bg-gray-100',
                          isChanged && 'ring-2 ring-amber-400'
                        )}
                      >
                        <input
                          type="checkbox"
                          checked={isAssigned}
                          onChange={() => handleRoleToggle(role.id)}
                          className="rounded border-gray-300 text-primary-600 focus:ring-primary-500"
                        />
                        <div className="ml-3 flex-1">
                          <p className="font-medium text-gray-900">{role.display_name}</p>
                          <p className="text-sm text-gray-500">{role.name}</p>
                        </div>
                        {role.is_system && (
                          <span className="text-xs bg-gray-200 text-gray-600 px-2 py-1 rounded">
                            System
                          </span>
                        )}
                      </label>
                    );
                  })}
                </div>

                {/* Effective Permissions Summary */}
                <div className="mt-6">
                  <label className="label">Effective Permissions</label>
                  <div className="bg-gray-50 rounded-lg p-4">
                    {selectedUser.roles && selectedUser.roles.length > 0 ? (
                      <p className="text-sm text-gray-600">
                        User has {selectedUser.roles.length} role(s) with combined permissions. View
                        individual roles for permission details.
                      </p>
                    ) : (
                      <p className="text-sm text-gray-500">
                        No roles assigned. User has no permissions.
                      </p>
                    )}
                  </div>
                </div>
              </div>
              <PluginSlot
                slot="user.detail.panels"
                params={{ user_id: selectedUser.id }}
                className="mt-6 space-y-4"
              />
            </div>

            <div className="p-6 border-t border-gray-200 space-y-3">
              <PluginSlot
                slot="user.detail.actions"
                params={{ user_id: selectedUser.id }}
                variant="bare"
                className="flex flex-wrap items-center gap-2"
              />
              <button
                onClick={() => deleteMutation.mutate(selectedUser.id)}
                disabled={deleteMutation.isPending}
                className="btn btn-danger w-full flex items-center justify-center"
              >
                {deleteMutation.isPending ? (
                  <Loader2 className="w-4 h-4 mr-2 animate-spin" />
                ) : (
                  <Trash2 className="w-4 h-4 mr-2" />
                )}
                Delete User
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

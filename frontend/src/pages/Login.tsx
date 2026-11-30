import { useState, useEffect, useMemo } from 'react';
import { useNavigate, useLocation, useSearchParams } from 'react-router-dom';
import { useMutation, useQuery } from '@tanstack/react-query';
import { Eye, EyeOff, Lock, User, AlertCircle, Shield } from 'lucide-react';
import {
  api,
  isEnrollmentSession,
  isMfaChallenge,
  setEnrollmentSessionToken,
  type AuthFactorDescriptor,
  type SessionResponse,
} from '../services/api';
import { consumeSessionLogoutReason, useAuthStore } from '../stores/authStore';
import { usePermissionsStore } from '../stores/permissionsStore';
import FactorChallenge from '../components/auth/FactorChallenge';
import EnrollmentSession, { type EnrollmentEnd } from '../components/auth/EnrollmentSession';
import { descriptorFromId, loginErrorMessage } from '../components/auth/authErrors';
import { t } from '../i18n';

export default function Login() {
  const navigate = useNavigate();
  const location = useLocation();
  const [searchParams] = useSearchParams();
  const login = useAuthStore((state) => state.login);
  const fetchPermissions = usePermissionsStore((state) => state.fetchPermissions);

  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [showPassword, setShowPassword] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [challenge, setChallenge] = useState<{
    id: string;
    factors: AuthFactorDescriptor[];
    /** SSO redirects carry factor ids only; descriptors are fetched. */
    fromRedirect: boolean;
  } | null>(null);
  // Enrollment-only sign-in (OQ-12); its token lives in the API client only.
  const [enrollment, setEnrollment] = useState<{ username: string; expiresIn: number } | null>(
    null
  );
  const [notice, setNotice] = useState<string | null>(null);

  useEffect(() => () => setEnrollmentSessionToken(null), []);

  const endEnrollment = (end: EnrollmentEnd) => {
    setEnrollmentSessionToken(null);
    setEnrollment(null);
    setPassword('');
    setNotice(end === 'enrolled' ? t('enrollment.signed_out') : null);
  };

  // Kinds and labels for factors named only by id in an SSO redirect.
  const { data: factorDescriptors } = useQuery({
    queryKey: ['authFactors'],
    queryFn: api.getAuthFactors,
    enabled: !!challenge?.fromRedirect,
    staleTime: 5 * 60 * 1000,
  });

  const challengeFactors = useMemo(() => {
    if (!challenge) {
      return [];
    }
    if (!challenge.fromRedirect || !factorDescriptors) {
      return challenge.factors;
    }
    return challenge.factors.map((f) => factorDescriptors.find((d) => d.id === f.id) ?? f);
  }, [challenge, factorDescriptors]);

  const from = (location.state as { from?: { pathname: string } })?.from?.pathname || '/';

  useEffect(() => {
    const logoutReason = consumeSessionLogoutReason();
    if (logoutReason) {
      setError(logoutReason);
    }
  }, []);

  // Query server info to check SAML status
  const { data: serverInfo } = useQuery({
    queryKey: ['serverInfo'],
    queryFn: api.getServerInfo,
    staleTime: 5 * 60 * 1000, // 5 minutes
  });

  // Check if SAML is enabled and configured
  const samlEnabled = serverInfo?.saml?.enabled && serverInfo?.saml?.configured;
  const samlLoginUrl = serverInfo?.saml?.login_url;

  // SSO sign-in that must enroll a second factor first: the enrollment-only
  // token arrives in the URL fragment (never sent to the server or logged).
  useEffect(() => {
    const params = new URLSearchParams(window.location.hash.replace(/^#/, ''));
    const token = params.get('enrollment_token');
    if (!token) return;
    window.history.replaceState(null, '', window.location.pathname + window.location.search);
    try {
      const payload = JSON.parse(atob(token.split('.')[1].replace(/-/g, '+').replace(/_/g, '/')));
      setEnrollmentSessionToken(token);
      setEnrollment({
        username: payload.username ?? '',
        expiresIn: Number(params.get('expires_in')) || 900,
      });
    } catch {
      setError('Failed to process SSO login');
    }
  }, []);

  // Handle SSO callback - check for tokens in URL from SAML redirect
  useEffect(() => {
    const fragment = new URLSearchParams(window.location.hash.replace(/^#/, ''));
    const accessToken = fragment.get('access_token');
    const error = searchParams.get('error');
    const challengeId = searchParams.get('challenge_id');

    if (challengeId) {
      // SSO login that still needs a second factor
      const ids = (searchParams.get('factors') || 'totp').split(',').filter(Boolean);
      setChallenge({ id: challengeId, factors: ids.map(descriptorFromId), fromRedirect: true });
      return;
    }

    if (error) {
      setError(decodeURIComponent(error));
      // Clean up URL
      navigate('/login', { replace: true });
      return;
    }

    if (accessToken) {
      // SAML login successful - store token and redirect
      const refreshToken = fragment.get('refresh_token');
      const redirect = fragment.get('redirect') || '/';
      window.history.replaceState(null, '', window.location.pathname);

      // Decode the JWT to get user info
      try {
        const payload = JSON.parse(atob(accessToken.split('.')[1]));
        login(
          {
            id: payload.sub,
            username: payload.username,
            email: payload.email,
            role: payload.roles?.[0] || 'viewer',
          },
          accessToken,
          refreshToken || undefined
        );
        fetchPermissions(payload.sub);
        navigate(redirect, { replace: true });
      } catch {
        setError('Failed to process SSO login');
        navigate('/login', { replace: true });
      }
    }
  }, [searchParams, login, fetchPermissions, navigate]);

  const completeLogin = async (data: SessionResponse) => {
    login(
      {
        id: data.user.id,
        username: data.user.username,
        email: data.user.email,
        role: data.user.role as 'admin' | 'user' | 'viewer',
      },
      data.access_token,
      data.refresh_token
    );
    // Fetch user permissions after successful login
    await fetchPermissions(data.user.id);
    navigate(from, { replace: true });
  };

  const loginMutation = useMutation({
    mutationFn: () => api.login(username, password),
    onSuccess: async (data) => {
      if (isMfaChallenge(data)) {
        setChallenge({ id: data.challenge_id, factors: data.factors, fromRedirect: false });
        return;
      }
      if (isEnrollmentSession(data)) {
        // Not a sign-in: the app stays signed out while a factor is added.
        setEnrollmentSessionToken(data.access_token);
        setEnrollment({ username: data.user.username, expiresIn: data.expires_in });
        return;
      }
      await completeLogin(data);
    },
    onError: (err: Error) => {
      setError(loginErrorMessage(err));
    },
  });

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    setError(null);
    setNotice(null);

    if (!username.trim()) {
      setError('Username is required');
      return;
    }

    if (!password) {
      setError('Password is required');
      return;
    }

    loginMutation.mutate();
  };

  const handleSsoLogin = () => {
    if (samlLoginUrl) {
      // Build the SAML login URL with redirect parameter
      const redirectUrl = encodeURIComponent(from);
      window.location.href = `${samlLoginUrl}?redirect=${redirectUrl}`;
    }
  };

  return (
    <div className="min-h-screen flex items-center justify-center bg-gray-100">
      <div className="max-w-md w-full mx-4">
        <div className="bg-white rounded-lg shadow-lg p-8">
          {/* Logo/Header */}
          <div className="text-center mb-8">
            <div className="inline-flex items-center justify-center w-16 h-16 rounded-full bg-primary-100 mb-4">
              <Lock className="w-8 h-8 text-primary-600" />
            </div>
            <h1 className="text-2xl font-bold text-gray-900">OpenVox WebUI</h1>
            <p className="text-gray-500 mt-2">Sign in to your account</p>
          </div>

          {/* Error Message */}
          {error && (
            <div
              role="alert"
              className="mb-6 p-4 bg-danger-50 border border-danger-200 rounded-lg flex items-start gap-3"
            >
              <AlertCircle className="w-5 h-5 text-danger-500 flex-shrink-0 mt-0.5" />
              <p className="text-sm text-danger-700">{error}</p>
            </div>
          )}

          {notice && (
            <div
              role="status"
              className="mb-6 p-4 bg-primary-50 border border-primary-200 rounded-lg text-sm text-primary-800"
            >
              {notice}
            </div>
          )}

          {/* Enrollment-only sign-in during a grace window (OQ-12) */}
          {enrollment && (
            <EnrollmentSession
              username={enrollment.username}
              expiresIn={enrollment.expiresIn}
              onDone={endEnrollment}
            />
          )}

          {/* Second factor (MFA policy) */}
          {challenge && (
            <FactorChallenge
              key={challenge.id}
              challengeId={challenge.id}
              factors={challengeFactors}
              onSession={completeLogin}
              onCancel={() => {
                setChallenge(null);
                setError(null);
              }}
              cancelLabel={t('mfa.back_to_sign_in')}
            />
          )}

          {/* SSO Button (shown when SAML is enabled) */}
          {!challenge && !enrollment && samlEnabled && samlLoginUrl && (
            <>
              <button
                type="button"
                onClick={handleSsoLogin}
                className="w-full flex items-center justify-center gap-2 py-2.5 px-4 border border-gray-300 rounded-lg shadow-sm text-sm font-medium text-gray-700 bg-white hover:bg-gray-50 focus:outline-none focus:ring-2 focus:ring-offset-2 focus:ring-primary-500 transition-colors"
              >
                <Shield className="w-5 h-5" />
                Sign in with SSO
              </button>

              {/* Divider */}
              <div className="relative my-6">
                <div className="absolute inset-0 flex items-center">
                  <div className="w-full border-t border-gray-300" />
                </div>
                <div className="relative flex justify-center text-sm">
                  <span className="px-2 bg-white text-gray-500">Or continue with password</span>
                </div>
              </div>
            </>
          )}

          {/* Login Form */}
          {!challenge && !enrollment && (
            <form onSubmit={handleSubmit} className="space-y-6">
              {/* Username Field */}
              <div>
                <label htmlFor="username" className="block text-sm font-medium text-gray-700 mb-2">
                  Username
                </label>
                <div className="relative">
                  <div className="absolute inset-y-0 left-0 pl-3 flex items-center pointer-events-none">
                    <User className="h-5 w-5 text-gray-400" />
                  </div>
                  <input
                    id="username"
                    name="username"
                    type="text"
                    autoComplete="username"
                    value={username}
                    onChange={(e) => setUsername(e.target.value)}
                    className="block w-full pl-10 pr-3 py-2.5 border border-gray-300 rounded-lg focus:ring-2 focus:ring-primary-500 focus:border-primary-500 text-gray-900 placeholder-gray-400"
                    placeholder="Enter your username"
                  />
                </div>
              </div>

              {/* Password Field */}
              <div>
                <label htmlFor="password" className="block text-sm font-medium text-gray-700 mb-2">
                  Password
                </label>
                <div className="relative">
                  <div className="absolute inset-y-0 left-0 pl-3 flex items-center pointer-events-none">
                    <Lock className="h-5 w-5 text-gray-400" />
                  </div>
                  <input
                    id="password"
                    name="password"
                    type={showPassword ? 'text' : 'password'}
                    autoComplete="current-password"
                    value={password}
                    onChange={(e) => setPassword(e.target.value)}
                    className="block w-full pl-10 pr-10 py-2.5 border border-gray-300 rounded-lg focus:ring-2 focus:ring-primary-500 focus:border-primary-500 text-gray-900 placeholder-gray-400"
                    placeholder="Enter your password"
                  />
                  <button
                    type="button"
                    onClick={() => setShowPassword(!showPassword)}
                    className="absolute inset-y-0 right-0 pr-3 flex items-center text-gray-400 hover:text-gray-600"
                  >
                    {showPassword ? <EyeOff className="h-5 w-5" /> : <Eye className="h-5 w-5" />}
                  </button>
                </div>
              </div>

              {/* Submit Button */}
              <button
                type="submit"
                disabled={loginMutation.isPending}
                className="w-full flex justify-center py-2.5 px-4 border border-transparent rounded-lg shadow-sm text-sm font-medium text-white bg-primary-600 hover:bg-primary-700 focus:outline-none focus:ring-2 focus:ring-offset-2 focus:ring-primary-500 disabled:opacity-50 disabled:cursor-not-allowed transition-colors"
              >
                {loginMutation.isPending ? (
                  <div className="flex items-center gap-2">
                    <div className="animate-spin rounded-full h-4 w-4 border-b-2 border-white" />
                    <span>Signing in...</span>
                  </div>
                ) : (
                  'Sign in'
                )}
              </button>
            </form>
          )}

          {/* Footer */}
          <div className="mt-6 text-center">
            <p className="text-sm text-gray-500">Infrastructure management powered by OpenVox</p>
          </div>
        </div>
      </div>
    </div>
  );
}

import { useState } from 'react';
import { History, RotateCcw, Loader2, ChevronDown, ChevronRight } from 'lucide-react';
import clsx from 'clsx';
import { useGroupVersions, useRestoreGroupVersion } from '../../hooks/useGroups';
import type { GroupFieldChange, GroupVersion, NodeGroup } from '../../types';

const ACTION_LABELS: Record<string, string> = {
  baseline: 'Initial state',
  create: 'Created',
  update: 'Edited',
  delete: 'Deleted',
  add_rule: 'Rule added',
  delete_rule: 'Rule removed',
  pin: 'Node pinned',
  unpin: 'Node unpinned',
  restore: 'Restored',
};

const FIELD_LABELS: Record<string, string> = {
  name: 'Name',
  description: 'Description',
  parent_id: 'Parent group',
  environment: 'Environment',
  is_environment_group: 'Environment group',
  match_all_nodes: 'Match all nodes',
  rule_match_type: 'Match type',
  classes: 'Classes',
  variables: 'Variables',
  rules: 'Classification rules',
  pinned_nodes: 'Pinned nodes',
  priority: 'Priority',
  expression: 'Expression',
  behavior: 'Behavior',
};

const fieldLabel = (f: string) => FIELD_LABELS[f] ?? f;
const show = (v: unknown) =>
  v === null || v === undefined || v === '' ? '—' : typeof v === 'string' ? v : JSON.stringify(v);
const isObject = (v: unknown): v is Record<string, unknown> =>
  typeof v === 'object' && v !== null && !Array.isArray(v);

/** Lines describing one field change, e.g. "+ added", "− removed", "a → b". */
function describeChange(c: GroupFieldChange): { sign: '+' | '−' | '~'; text: string }[] {
  if (Array.isArray(c.before) || Array.isArray(c.after)) {
    const before = (Array.isArray(c.before) ? c.before : []) as unknown[];
    const after = (Array.isArray(c.after) ? c.after : []) as unknown[];
    return [
      ...after
        .filter((x) => !before.includes(x))
        .map((x) => ({ sign: '+' as const, text: show(x) })),
      ...before
        .filter((x) => !after.includes(x))
        .map((x) => ({ sign: '−' as const, text: show(x) })),
    ];
  }
  if (isObject(c.before) || isObject(c.after)) {
    const b = isObject(c.before) ? c.before : {};
    const a = isObject(c.after) ? c.after : {};
    const lines: { sign: '+' | '−' | '~'; text: string }[] = [];
    for (const k of Object.keys(a)) {
      if (!(k in b)) lines.push({ sign: '+', text: `${k}: ${show(a[k])}` });
      else if (JSON.stringify(a[k]) !== JSON.stringify(b[k]))
        lines.push({ sign: '~', text: `${k}: ${show(b[k])} → ${show(a[k])}` });
    }
    for (const k of Object.keys(b))
      if (!(k in a)) lines.push({ sign: '−', text: `${k}: ${show(b[k])}` });
    return lines;
  }
  return [{ sign: '~', text: `${show(c.before)} → ${show(c.after)}` }];
}

function summary(v: GroupVersion): string {
  if (v.action === 'restore' && v.restored_from) return `Restored to version ${v.restored_from}`;
  const label = ACTION_LABELS[v.action] ?? v.action;
  if (v.action === 'update' && v.changes.length)
    return `${label}: ${v.changes.map((c) => fieldLabel(c.field)).join(', ')}`;
  return label;
}

const SIGN_STYLE = { '+': 'text-green-700', '−': 'text-red-700', '~': 'text-amber-700' } as const;

interface Props {
  groupId: string;
  canRestore: boolean;
  isGenerated?: boolean;
  onRestored: (group: NodeGroup) => void;
}

/** Change history of a group: who changed what and when, with restore. */
export default function GroupHistory({ groupId, canRestore, isGenerated, onRestored }: Props) {
  const { data: versions = [], isLoading, error } = useGroupVersions(groupId);
  const restore = useRestoreGroupVersion();
  const [open, setOpen] = useState<number | null>(null);
  const [restoreError, setRestoreError] = useState<string | null>(null);

  const latest = versions[0]?.version;

  const doRestore = (v: GroupVersion) => {
    if (
      !window.confirm(
        `Restore this group to version ${v.version}?\n\nThe current state is kept in the history and can be restored again.`
      )
    )
      return;
    setRestoreError(null);
    restore.mutate(
      { groupId, version: v.version },
      {
        onSuccess: onRestored,
        onError: (e) => {
          const msg = (e as { response?: { data?: { error?: { message?: string } } } })?.response
            ?.data?.error?.message;
          setRestoreError(msg ?? 'Could not restore this version');
        },
      }
    );
  };

  return (
    <div>
      <div className="mb-4">
        <h3 className="font-semibold text-gray-900">History</h3>
        <p className="text-sm text-gray-600">
          Every change to this group, with who made it and when. A previous version can be restored.
        </p>
      </div>

      {restoreError && (
        <div className="mb-3 p-3 bg-red-50 border border-red-200 rounded text-sm text-red-700">
          {restoreError}
        </div>
      )}

      {isLoading ? (
        <div className="flex justify-center py-8">
          <Loader2 className="w-5 h-5 animate-spin text-gray-400" />
        </div>
      ) : error ? (
        <div className="text-sm text-red-600">Could not load the history.</div>
      ) : versions.length === 0 ? (
        <div className="text-center py-8 bg-gray-50 rounded-lg text-gray-500">
          <History className="w-8 h-8 mx-auto mb-2 text-gray-300" />
          <p>No history yet</p>
          <p className="text-sm">Changes made from now on will be listed here</p>
        </div>
      ) : (
        <ul className="divide-y divide-gray-100 border border-gray-200 rounded-lg">
          {versions.map((v) => {
            const expanded = open === v.version;
            return (
              <li key={v.id} className="p-3">
                <div className="flex items-start gap-3">
                  <button
                    onClick={() => setOpen(expanded ? null : v.version)}
                    className="mt-0.5 text-gray-400 hover:text-gray-600"
                    aria-label={expanded ? 'Hide changes' : 'Show changes'}
                  >
                    {expanded ? (
                      <ChevronDown className="w-4 h-4" />
                    ) : (
                      <ChevronRight className="w-4 h-4" />
                    )}
                  </button>
                  <div className="flex-1 min-w-0">
                    <div className="flex items-center gap-2">
                      <span className="text-xs font-mono bg-gray-100 text-gray-600 px-1.5 py-0.5 rounded">
                        v{v.version}
                      </span>
                      <span className="text-sm font-medium text-gray-900 truncate">
                        {summary(v)}
                      </span>
                      {v.version === latest && (
                        <span className="text-xs bg-primary-50 text-primary-700 px-1.5 py-0.5 rounded">
                          current
                        </span>
                      )}
                    </div>
                    <div className="text-xs text-gray-500 mt-0.5">
                      {v.username ? `by ${v.username}` : 'by system'} ·{' '}
                      {new Date(v.created_at).toLocaleString()}
                    </div>
                  </div>
                  {canRestore && !isGenerated && v.version !== latest && v.action !== 'delete' && (
                    <button
                      onClick={() => doRestore(v)}
                      disabled={restore.isPending}
                      className="btn btn-secondary text-xs flex items-center"
                    >
                      <RotateCcw className="w-3.5 h-3.5 mr-1" />
                      Restore
                    </button>
                  )}
                </div>
                {expanded && (
                  <div className="mt-3 ml-7 space-y-2">
                    {v.changes.length === 0 ? (
                      <p className="text-xs text-gray-500">No field changes recorded.</p>
                    ) : (
                      v.changes.map((c) => (
                        <div key={c.field}>
                          <div className="text-xs font-medium text-gray-700">
                            {fieldLabel(c.field)}
                          </div>
                          <ul className="font-mono text-xs break-all">
                            {describeChange(c).map((l, i) => (
                              <li key={i} className={clsx(SIGN_STYLE[l.sign])}>
                                {l.sign} {l.text}
                              </li>
                            ))}
                          </ul>
                        </div>
                      ))
                    )}
                  </div>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}

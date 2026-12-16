import { useEffect, useState } from 'react';
import { keel } from '@/lib/tauri';
import { errorMessage } from '@/lib/portal';
import { useSyncStore } from '@/stores/sync';
import { PortalDrawer } from './PortalDrawer';
import { ErrorNote } from './ErrorNote';
import { bodyTextStyle, buttonStyle, inputStyle, labelStyle } from './styles';

interface RequestDocumentDrawerProps {
  open: boolean;
  matterId: string;
  matterTitle: string;
  onClose: () => void;
  onRequested?: () => void;
}

/** Ask the client for a document. It appears in their portal's upload area. */
export function RequestDocumentDrawer({ open, matterId, matterTitle, onClose, onRequested }: RequestDocumentDrawerProps) {
  const refreshSync = useSyncStore(s => s.refresh);
  const [title, setTitle] = useState('');
  const [body, setBody] = useState('');
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (open) { setTitle(''); setBody(''); setError(null); }
  }, [open]);

  const submit = async () => {
    if (!title.trim()) { setError('Say which document you need.'); return; }
    setSaving(true);
    setError(null);
    try {
      await keel.portal.requestDocument({ matterId, title: title.trim(), body: body.trim() || undefined });
      void refreshSync();
      onRequested?.();
      onClose();
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <PortalDrawer
      open={open}
      title="Request a document"
      subtitle={matterTitle}
      onClose={onClose}
      footer={<>
        <button type="button" onClick={onClose} style={buttonStyle('quiet')}>Cancel</button>
        <button type="button" onClick={submit} disabled={saving} style={buttonStyle('primary', saving)}>
          {saving ? 'Sending…' : 'Send request'}
        </button>
      </>}
    >
      <p style={bodyTextStyle}>
        The client sees this request in their portal and can upload the document there.
        Uploads are virus-scanned and wait in <strong>Client Portal → Inbox</strong> until you accept them.
      </p>
      <div>
        <label style={labelStyle} htmlFor="request-title">Document needed</label>
        <input id="request-title" value={title} onChange={e => setTitle(e.target.value)} maxLength={200}
          placeholder="e.g. Signed power of attorney (Form TM-M)" style={inputStyle} autoFocus />
      </div>
      <div>
        <label style={labelStyle} htmlFor="request-body">Note to the client (optional)</label>
        <textarea id="request-body" value={body} onChange={e => setBody(e.target.value)} maxLength={2000}
          placeholder="Anything they should know — format, deadline, who should sign"
          style={{ ...inputStyle, minHeight: 96, resize: 'vertical' }} />
      </div>
      <ErrorNote message={error} />
    </PortalDrawer>
  );
}

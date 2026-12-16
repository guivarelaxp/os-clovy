import { type FormEvent, useEffect, useState } from "react";
import { useT } from "../../i18n";
import { type FolderDto } from "../../lib/tauri";
import { Dialog, DialogField } from "../ui/Dialog";
type ProjectSettingsDialogProps = {
  open: boolean;
  folder: FolderDto;
  onClose: () => void;
  /** Persist name / description (the existing rename path). */
  onSaveDetails: (name: string, description?: string) => Promise<unknown> | void;
  /** Hand delete back to the caller so it can run its own confirmation. */
  onRequestDelete: () => void;
};

export function ProjectSettingsDialog({
  open,
  folder,
  onClose,
  onSaveDetails,
  onRequestDelete,
}: ProjectSettingsDialogProps) {
  const t = useT();
  const [name, setName] = useState(folder.name);
  const [description, setDescription] = useState(folder.description ?? "");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string>();

  useEffect(() => {
    if (!open) return;
    setName(folder.name);
    setDescription(folder.description ?? "");
    setSaving(false);
    setError(undefined);
  }, [open, folder.name, folder.description]);

  function handleClose() {
    if (saving) return;
    onClose();
  }

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const trimmedName = name.trim();
    if (!trimmedName || saving) return;
    setSaving(true);
    try {
      const trimmedDescription = description.trim();
      const detailsChanged =
        trimmedName !== folder.name || trimmedDescription !== (folder.description ?? "");
      if (detailsChanged) {
        await onSaveDetails(trimmedName, trimmedDescription || undefined);
      }
      onClose();
    } catch (caught) {
      setError(messageFromCaught(caught));
    } finally {
      setSaving(false);
    }
  }

  return (
    <Dialog
      open={open}
      onClose={handleClose}
      title={t("notes.projectSettings.title")}
      width={520}
      className="project-settings-dialog"
      initialFocusSelector='input[name="project-name"]'
      footer={
        <>
          <button
            type="button"
            className="primary-action primary-destructive-ghost"
            disabled={saving}
            onClick={() => {
              onClose();
              onRequestDelete();
            }}
          >
            {t("notes.projectSettings.delete")}
          </button>
          <div className="dialog-footer-group">
            <button
              type="button"
              className="primary-action"
              onClick={handleClose}
              disabled={saving}
            >
              {t("common.cancel")}
            </button>
            <button
              type="submit"
              form="project-settings-form"
              className="primary-action primary-solid"
              disabled={saving || name.trim().length === 0}
            >
              {saving ? t("notes.folders.edit.saving") : t("common.save")}
            </button>
          </div>
        </>
      }
    >
      <form id="project-settings-form" className="dialog-body" onSubmit={handleSubmit}>
        <DialogField label={t("notes.folders.field.name")} htmlFor="project-name">
          <input
            id="project-name"
            name="project-name"
            className="dialog-input"
            autoComplete="off"
            value={name}
            onChange={(event) => setName(event.currentTarget.value)}
            maxLength={120}
          />
        </DialogField>

        <DialogField label={t("notes.folders.field.description")} htmlFor="project-description">
          <textarea
            id="project-description"
            name="project-description"
            className="dialog-textarea"
            placeholder={t("notes.folders.field.descriptionPlaceholder")}
            value={description}
            onChange={(event) => setDescription(event.currentTarget.value)}
            rows={2}
            maxLength={400}
          />
        </DialogField>

        {error ? (
          <p className="settings-row-error" role="alert">
            {error}
          </p>
        ) : null}
      </form>
    </Dialog>
  );
}

function messageFromCaught(caught: unknown) {
  if (caught && typeof caught === "object" && "message" in caught) {
    return String((caught as { message: unknown }).message);
  }
  return String(caught);
}

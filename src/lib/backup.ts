import { closeDb, getDb, isTauri } from "../db/client";

/*
 * Automatic backups with a fixed number of files, like in Slate: four slots, each
 * overwritten once it is older than its interval. A backup is a complete copy of the
 * database (`VACUUM INTO`), so restoring brings back everything as it was.
 * Location: %APPDATA%\com.dylan.hobbymanager\backups\backup-<slot>.db
 */

const DAY = 86_400_000;

export const BACKUP_SLOTS = [
  { key: "daily", label: "Täglich", maxAge: DAY },
  { key: "3days", label: "Alle 3 Tage", maxAge: 3 * DAY },
  { key: "weekly", label: "Wöchentlich", maxAge: 7 * DAY },
  { key: "monthly", label: "Monatlich", maxAge: 30 * DAY },
] as const;

export type SlotKey = (typeof BACKUP_SLOTS)[number]["key"];
export type BackupInfo = { slot: SlotKey; modified: number; size: number };

async function invoke<T>(cmd: string, args?: Record<string, unknown>) {
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<T>(cmd, args);
}

export const backupsAvailable = isTauri;

export async function listBackups(): Promise<BackupInfo[]> {
  return backupsAvailable() ? invoke<BackupInfo[]>("backup_list") : [];
}

/** Writes one slot now. */
async function writeSlot(slot: SlotKey) {
  const db = await getDb();
  const tmp = await invoke<string>("backup_prepare");
  await db.execute(`VACUUM INTO '${tmp.replaceAll("'", "''")}'`);
  await invoke("backup_commit", { slot });
}

/** Writes every slot that is missing or too old; `force` writes the daily one in any case. */
export async function runBackups(force = false) {
  if (!backupsAvailable()) return;
  const db = await getDb();
  const [{ n }] = await db.select<{ n: number }>("SELECT COUNT(*) AS n FROM hobby");
  if (n === 0) return; // nothing to keep yet
  const existing = new Map((await listBackups()).map((b) => [b.slot, b.modified]));
  const now = Date.now();
  for (const s of BACKUP_SLOTS) {
    const last = existing.get(s.key);
    if (last && now - last < s.maxAge && !(force && s.key === "daily")) continue;
    await writeSlot(s.key);
  }
}

/**
 * Replaces the database with a backup and reloads the app. The current state is kept as
 * backups/before-restore.db, so even a restore can be undone by hand.
 */
export async function restoreBackup(slot: SlotKey) {
  await closeDb();
  await invoke("backup_restore", { slot });
  location.reload();
}

export const openBackupFolder = () => invoke("backup_open_folder");

/** Check at start (a little later, so it doesn't slow down opening) and then every hour. */
export function startBackups() {
  if (!backupsAvailable()) return;
  const tick = () => runBackups().catch((e) => console.error("Backup fehlgeschlagen", e));
  setTimeout(tick, 10_000);
  setInterval(tick, 60 * 60_000);
}

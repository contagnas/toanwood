import { savedWorkspaceSchema, type BrowserWorkspace, type SavedBrowserWorkspace } from "./types.ts";

let database: Promise<IDBDatabase> | undefined;
const workspaceKey = "workspace";

function openDatabase() {
  database ??= new Promise<IDBDatabase>((resolve, reject) => {
    const request = indexedDB.open("toanwood", 1);
    request.onupgradeneeded = () => request.result.createObjectStore("settings");
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  }).catch((error: unknown) => {
    database = undefined;
    throw error;
  });
  return database;
}

export async function loadRig() {
  const db = await openDatabase();
  return new Promise<SavedBrowserWorkspace | undefined>((resolve, reject) => {
    const request = db.transaction("settings").objectStore("settings").get(workspaceKey);
    request.onsuccess = () => {
      const value: unknown = request.result;
      if (value === undefined) return resolve(undefined);
      const data = savedWorkspaceSchema.safeParse(value);
      if (data.success && data.data.preset < data.data.rigs.length) return resolve(data.data);
      reject(new Error("The saved rig is invalid."));
    };
    request.onerror = () => reject(request.error);
  });
}

export async function saveRig(rig: BrowserWorkspace) {
  const db = await openDatabase();
  return new Promise<void>((resolve, reject) => {
    const transaction = db.transaction("settings", "readwrite");
    transaction.oncomplete = () => resolve();
    transaction.onabort = () => reject(transaction.error);
    transaction.objectStore("settings").put({ ...rig, storageVersion: crypto.randomUUID() }, workspaceKey);
  });
}

// An offline tab may have edited its rigs while the server was preparing the
// download. Re-read and upload those edits before replacing the browser copy.
export async function saveMergedRig(rig: BrowserWorkspace, expected: string | null) {
  const db = await openDatabase();
  return new Promise<string | undefined>((resolve, reject) => {
    const transaction = db.transaction("settings", "readwrite");
    const store = transaction.objectStore("settings");
    const read = store.get(workspaceKey);
    let version: string | undefined;
    transaction.oncomplete = () => resolve(version);
    transaction.onabort = () => reject(transaction.error);
    read.onsuccess = () => {
      const value: unknown = read.result;
      const current = savedWorkspaceSchema.safeParse(value);
      if (value !== undefined && !current.success) return;
      const currentVersion = current.success ? current.data.storageVersion : null;
      if (currentVersion !== expected) return;
      version = crypto.randomUUID();
      store.put({ ...rig, storageVersion: version }, workspaceKey);
    };
  });
}

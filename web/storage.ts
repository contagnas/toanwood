import { browserWorkspaceSchema, type BrowserWorkspace } from "./types.ts";

let database: Promise<IDBDatabase> | undefined;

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
  return new Promise<BrowserWorkspace | undefined>((resolve, reject) => {
    const request = db.transaction("settings").objectStore("settings").get("rig");
    request.onsuccess = () => {
      const value: unknown = request.result;
      if (value === undefined) return resolve(undefined);
      const data = browserWorkspaceSchema.safeParse(value);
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
    transaction.objectStore("settings").put(rig, "rig");
  });
}

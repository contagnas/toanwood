let database;

function openDatabase() {
  database ??= new Promise((resolve, reject) => {
    const request = indexedDB.open("toanwood", 1);
    request.onupgradeneeded = () => request.result.createObjectStore("settings");
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
  return database;
}

export async function loadRig() {
  const db = await openDatabase();
  return new Promise((resolve, reject) => {
    const request = db.transaction("settings").objectStore("settings").get("rig");
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}

export async function saveRig(rig) {
  const db = await openDatabase();
  return new Promise((resolve, reject) => {
    const transaction = db.transaction("settings", "readwrite");
    transaction.oncomplete = () => resolve();
    transaction.onabort = () => reject(transaction.error);
    transaction.objectStore("settings").put(rig, "rig");
  });
}

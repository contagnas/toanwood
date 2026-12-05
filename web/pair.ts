import type { PairingMessage } from "./types.ts";

const params = new URLSearchParams(location.search);
const origin = params.get("origin");
const state = params.get("state");
const allow = document.getElementById("allow");
const result = document.getElementById("result");
const displayOrigin = document.getElementById("origin");
const cancel = document.getElementById("cancel");

if (!(allow instanceof HTMLButtonElement) || !result || !displayOrigin || !cancel) {
  throw new Error("ToanWood pairing controls are missing.");
}
displayOrigin.textContent = origin ?? "";
cancel.onclick = () => window.close();
const opener: unknown = window.opener;
allow.disabled = true;

if (!origin || !state || !isPopupOpener(opener)) {
  result.textContent = "Open this window from the ToanWood page you want to connect.";
} else {
  allow.disabled = false;
  allow.onclick = async () => {
    allow.disabled = true;
    try {
      const response = await fetch(`/api/v1/bootstrap?${new URLSearchParams({ origin })}`, {
        headers: { "X-ToanWood-Client": "1" }, credentials: "omit",
      });
      const value: unknown = await response.json();
      if (!response.ok) {
        const error = field(value, "error");
        throw new Error(typeof error === "string" ? error : "ToanWood pairing failed.");
      }
      const token = field(value, "token");
      if (typeof token !== "string" || !/^[a-f0-9]{64}$/.test(token)) throw new Error("ToanWood returned an invalid pairing token.");
      const message: PairingMessage = { type: "toanwood-pair", state, token };
      opener.postMessage(message, origin);
      result.textContent = "Paired. You can return to ToanWood.";
    } catch (error) {
      result.textContent = error instanceof Error ? error.message : String(error);
      allow.disabled = false;
    }
  };
}

// Cross-origin WindowProxy objects expose postMessage without exposing the Window prototype.
function isPopupOpener(value: unknown): value is Pick<Window, "postMessage"> {
  return typeof value === "object" && value !== null && typeof Reflect.get(value, "postMessage") === "function";
}

function field(value: unknown, name: string): unknown {
  if (typeof value === "object" && value !== null && name in value) return Reflect.get(value, name);
  return undefined;
}

import type { oauthCallbackSchema } from "./types.ts";
import type { z } from "zod/mini";

const params = new URLSearchParams(location.search);
history.replaceState(null, "", location.pathname);
const state = params.get("state");
if (state && /^[A-Za-z0-9_-]{43}$/.test(state)) {
  const channel = new BroadcastChannel(`toanwood:tone3000:${state}`);
  const message: z.infer<typeof oauthCallbackSchema> = {
    state, code: params.get("code"), toneId: params.get("tone_id"),
    error: params.get("error"), canceled: params.get("canceled") === "true",
  };
  channel.postMessage(message);
  setTimeout(() => {
    channel.close();
    window.close();
  }, 100);
}

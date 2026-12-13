import { z } from "zod/mini";
import {
  apiErrorSchema, catalogPage, modelSchema, oauthCallbackSchema, parseStored, queryParams, toneSchema, userSchema,
  type Architecture, type BrowserCapture, type CatalogService, type Model, type Query, type Tone, type TrendingGear,
} from "./types.ts";

const HOME = "https://www.tone3000.com";
const API = `${HOME}/api/v1`;
const CLIENT_ID = "t3k_pub_dKgKYuVHFT_jXyTgeFjuz5gQbvfpH1Ha";
const CALLBACK = new URL("./tone3000-callback.html", import.meta.url).href;
const LOGIN_KEY = "toanwood.tone3000";
const LIMIT = 32 * 1024 * 1024;
const tokenResponseSchema = z.object({
  access_token: z.string().check(z.minLength(1)), refresh_token: z.string().check(z.minLength(1)), expires_in: z.number(),
});
const loginSchema = z.extend(tokenResponseSchema, { expiresAt: z.number() });
type Login = z.infer<typeof loginSchema>;
let memoryLogin: Login | null = null;
let storageAvailable = true;
let refreshing: Promise<string> | undefined;

export function httpsUrl(value: string | null | undefined) {
  if (!value) return "";
  try {
    const url = new URL(value);
    if (url.protocol === "https:" && !url.username && !url.password) return url.href;
  } catch { /* Missing or malformed link. */ }
  return "";
}

function toneUrl(value: string | null | undefined) {
  const url = httpsUrl(value);
  return url && ["tone3000.com", "www.tone3000.com"].includes(new URL(url).hostname) ? url : "";
}

function sourceUrl(value: string | null | undefined) {
  const address = toneUrl(value);
  if (!address) return "";
  const url = new URL(address);
  return url.origin + url.pathname;
}

function login() {
  if (storageAvailable) {
    try {
      return parseStored(LOGIN_KEY, loginSchema);
    } catch {
      storageAvailable = false;
    }
  }
  return memoryLogin;
}

function remember(tokens: Login | null) {
  memoryLogin = tokens;
  try {
    if (tokens) localStorage.setItem(LOGIN_KEY, JSON.stringify(tokens));
    else localStorage.removeItem(LOGIN_KEY);
  } catch {
    storageAvailable = false;
  }
}

class SignInRequired extends Error {
  constructor() {
    super("Sign in to TONE3000 to continue.");
  }
}

async function exchange(fields: Record<string, string>) {
  const response = await fetch(`${API}/oauth/token`, {
    method: "POST",
    body: new URLSearchParams({ client_id: CLIENT_ID, ...fields }),
    signal: AbortSignal.timeout(20000),
  });
  const value: unknown = await response.json();
  if (!response.ok) {
    const error = apiErrorSchema.safeParse(value);
    if (error.success && error.data.error === "invalid_grant") throw new SignInRequired();
    throw new Error(`TONE3000 could not finish sign-in (HTTP ${response.status}).`);
  }
  const tokens = tokenResponseSchema.safeParse(value);
  if (!tokens.success) throw new Error("TONE3000 did not return a complete session.");
  return { ...tokens.data, expiresAt: Date.now() + tokens.data.expires_in * 1000 };
}

async function accessToken(rejected?: string) {
  const tokens = login();
  if (!tokens) throw new SignInRequired();
  if (tokens.access_token !== rejected && tokens.expiresAt > Date.now() + 30000) return tokens.access_token;
  if (!refreshing) {
    const refresh = async () => {
      const current = login();
      if (!current) throw new SignInRequired();
      if (current.access_token !== rejected && current.expiresAt > Date.now() + 30000) return current.access_token;
      try {
        const fresh = await exchange({ grant_type: "refresh_token", refresh_token: current.refresh_token });
        if (login()?.refresh_token === current.refresh_token) remember(fresh);
        return fresh.access_token;
      } catch (error) {
        if (error instanceof SignInRequired && login()?.refresh_token === current.refresh_token) remember(null);
        throw error;
      }
    };
    refreshing = (async () => navigator.locks ? await navigator.locks.request(LOGIN_KEY, refresh) : await refresh())()
      .finally(() => { refreshing = undefined; });
  }
  return refreshing;
}

async function authorized(url: string | URL, signal?: AbortSignal) {
  const deadline = AbortSignal.timeout(30000);
  const send = (token: string) => fetch(url, {
    headers: { Authorization: `Bearer ${token}` },
    signal: signal ? AbortSignal.any([signal, deadline]) : deadline,
  });
  const token = await accessToken();
  let response = await send(token);
  if (response.status === 401) response = await send(await accessToken(token));
  if (response.status === 401) throw new SignInRequired();
  if (response.status === 429) throw new Error("TONE3000 is rate limiting requests. Try again shortly.");
  if (!response.ok) throw new Error(`TONE3000 returned HTTP ${response.status}.`);
  return response;
}

async function api<T>(schema: z.ZodMiniType<T>, path: string, params: Query = {}, signal?: AbortSignal): Promise<T> {
  const url = new URL(API + path);
  url.search = queryParams(params).toString();
  const value: unknown = await (await authorized(url, signal)).json();
  return schema.parse(value);
}

function base64url(bytes: Uint8Array) {
  return btoa(String.fromCharCode(...bytes)).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
}

async function session(signal: AbortSignal) {
  if (!login()) return null;
  try {
    return await api(userSchema, "/user", {}, signal);
  } catch (error) {
    if (error instanceof SignInRequired) return null;
    throw error;
  }
}

async function authorize(signal: AbortSignal) {
  if (!crypto.subtle) throw new Error("TONE3000 sign-in requires HTTPS or localhost.");
  const popup = window.open("", "_blank", "popup,width=960,height=760");
  if (!popup) throw new Error("Allow pop-ups for ToanWood to open TONE3000.");
  const state = base64url(crypto.getRandomValues(new Uint8Array(32)));
  const verifier = base64url(crypto.getRandomValues(new Uint8Array(32)));
  const channel = new BroadcastChannel(`toanwood:tone3000:${state}`);
  try {
    const user = await session(signal);
    const challenge = base64url(new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(verifier))));
    signal.throwIfAborted();
    const url = new URL(`${API}/oauth/authorize`);
    url.search = queryParams({
      client_id: CLIENT_ID, redirect_uri: CALLBACK, response_type: "code", state,
      code_challenge: challenge, code_challenge_method: "S256", menubar: "true",
    }).toString();
    if (user) {
      url.searchParams.set("prompt", "select_tone");
      url.searchParams.set("preview", "true");
    }
    const callback = await new Promise<z.infer<typeof oauthCallbackSchema>>((resolve, reject) => {
      const timeout = setTimeout(() => finish(new Error("TONE3000 sign-in timed out.")), 300000);
      const cancel = () => finish(new Error("TONE3000 sign-in was canceled."));
      function finish(result: Error | z.infer<typeof oauthCallbackSchema>) {
        clearTimeout(timeout);
        signal.removeEventListener("abort", cancel);
        channel.onmessage = null;
        if (result instanceof Error) reject(result);
        else resolve(result);
      }
      signal.addEventListener("abort", cancel, { once: true });
      channel.onmessage = ({ data }: MessageEvent<unknown>) => {
        const result = oauthCallbackSchema.safeParse(data);
        if (result.success && result.data.state === state) finish(result.data);
      };
      popup.location.replace(url.href);
    });
    if (callback.code) {
      const tokens = await exchange({ grant_type: "authorization_code", code: callback.code, code_verifier: verifier, redirect_uri: CALLBACK });
      signal.throwIfAborted();
      remember(tokens);
    }
    if (callback.canceled) return null;
    if (callback.error || !callback.code) throw new Error("TONE3000 sign-in did not finish.");
    const id = callback.toneId && /^\d+$/.test(callback.toneId) ? Number(callback.toneId) : 0;
    return Number.isSafeInteger(id) && id > 0 ? id : null;
  } finally {
    channel.close();
    popup.close();
  }
}

export function captureSlot(tone: Tone): 1 | 2 | 3 | undefined {
  if (tone.format === "nam") return 1;
  if (tone.format === "ir" && tone.gear === "cab") return 2;
  if (tone.format === "ir" && tone.gear === "space") return 3;
  return undefined;
}

export function matchesTrendingGear(tone: Tone, gear: TrendingGear) {
  return tone.gear === gear || (gear === "amp-cab" && tone.gear === "full-rig");
}

function models(tone: Tone, architecture: Architecture, page: number, signal?: AbortSignal) {
  const params: Query = { tone_id: tone.id, page, page_size: 300 };
  if (tone.format === "nam") params.architecture = architecture;
  return api(catalogPage(modelSchema), "/models", params, signal);
}

async function download(tone: Tone, model: Model, signal: AbortSignal): Promise<BrowserCapture> {
  const url = toneUrl(model.model_url);
  if (!url) throw new Error("TONE3000 returned an invalid download address.");
  const response = await authorized(url, signal);
  if (!response.body) throw new Error("TONE3000 returned an empty download.");
  const reader = response.body.getReader();
  const chunks: BlobPart[] = [];
  let size = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      size += value.byteLength;
      if (size > LIMIT) throw new Error("This capture is larger than 32 MiB.");
      chunks.push(value);
    }
  } finally {
    await reader.cancel().catch(() => {});
  }
  const extension = tone.format === "nam" ? ".nam" : ".wav";
  return {
    file: new File(chunks, `${model.name}${extension}`),
    name: model.name,
    source: {
      provider: "TONE3000", toneId: tone.id, modelId: model.id, model: model.name, title: tone.title,
      creator: tone.user.username, image: httpsUrl(tone.images?.[0]), gear: tone.gear,
      format: tone.format, license: tone.license, url: sourceUrl(tone.url), downloadUrl: sourceUrl(url),
    },
  };
}

export const browserCatalog: CatalogService & { download: typeof download } = {
  session,
  authorize,
  async trending(gear, signal) {
    return (await api(catalogPage(toneSchema), "/tones/trending", { gear }, signal)).data;
  },
  tone: (id, signal) => api(toneSchema, `/tones/${id}`, {}, signal),
  models,
  download,
  signout: async () => remember(null),
};

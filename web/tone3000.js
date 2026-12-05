const HOME = "https://www.tone3000.com";
const API = `${HOME}/api/v1`;
const CLIENT_ID = "t3k_pub_dKgKYuVHFT_jXyTgeFjuz5gQbvfpH1Ha";
const CALLBACK = new URL("./tone3000-callback.html", import.meta.url).href;
const LOGIN_KEY = "toanwood.tone3000";
export const SLOTS = [
  { label: "Pedal", gears: ["pedal"], format: "nam" },
  { label: "Amp", gears: ["amp", "amp-cab"], format: "nam" },
  { label: "Cabinet", gears: ["cab"], format: "ir" },
  { label: "Reverb", gears: ["space"], format: "ir" },
];
export const GEAR_LABELS = { pedal: "Pedal", amp: "Amp head", "amp-cab": "Amp + cab", "full-rig": "Amp + cab", cab: "Cabinet", space: "Reverb" };
const LIMIT = 32 * 1024 * 1024;
let memoryLogin;
let storageAvailable = true;
let refreshing;

export function httpsUrl(value) {
  try {
    const url = new URL(value);
    if (url.protocol === "https:" && !url.username && !url.password) return url.href;
  } catch { /* Missing or malformed link. */ }
  return "";
}

function toneUrl(value) {
  const url = httpsUrl(value);
  return url && ["tone3000.com", "www.tone3000.com"].includes(new URL(url).hostname) ? url : "";
}

function sourceUrl(value) {
  const address = toneUrl(value);
  if (!address) return "";
  const url = new URL(address);
  return url.origin + url.pathname;
}

function login() {
  if (storageAvailable) {
    try {
      return JSON.parse(localStorage.getItem(LOGIN_KEY));
    } catch {
      storageAvailable = false;
    }
  }
  return memoryLogin;
}

function remember(tokens) {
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

async function exchange(fields) {
  const response = await fetch(`${API}/oauth/token`, {
    method: "POST",
    body: new URLSearchParams({ client_id: CLIENT_ID, ...fields }),
    signal: AbortSignal.timeout(20000),
  });
  const tokens = await response.json();
  if (!response.ok) {
    if (tokens.error === "invalid_grant") throw new SignInRequired();
    throw new Error(`TONE3000 could not finish sign-in (HTTP ${response.status}).`);
  }
  if (!tokens.access_token || !tokens.refresh_token) throw new Error("TONE3000 did not return a complete session.");
  return { ...tokens, expiresAt: Date.now() + tokens.expires_in * 1000 };
}

async function accessToken(rejected) {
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
    refreshing = (navigator.locks ? navigator.locks.request(LOGIN_KEY, refresh) : refresh())
      .finally(() => { refreshing = undefined; });
  }
  return refreshing;
}

async function authorized(url) {
  const send = token => fetch(url, { headers: { Authorization: `Bearer ${token}` }, signal: AbortSignal.timeout(30000) });
  const token = await accessToken();
  let response = await send(token);
  if (response.status === 401) response = await send(await accessToken(token));
  if (response.status === 401) throw new SignInRequired();
  if (response.status === 429) throw new Error("TONE3000 is rate limiting requests. Try again shortly.");
  if (!response.ok) throw new Error(`TONE3000 returned HTTP ${response.status}.`);
  return response;
}

async function api(path, params = {}) {
  const url = new URL(API + path);
  url.search = new URLSearchParams(params);
  return (await authorized(url)).json();
}

function base64url(bytes) {
  return btoa(String.fromCharCode(...bytes)).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
}

async function authorize(signal, selection) {
  if (!crypto.subtle) throw new Error("TONE3000 sign-in requires HTTPS or localhost.");
  const popup = window.open("", "_blank", "popup,width=960,height=760");
  if (!popup) throw new Error("Allow pop-ups for ToanWood to open TONE3000.");
  const state = base64url(crypto.getRandomValues(new Uint8Array(32)));
  const verifier = base64url(crypto.getRandomValues(new Uint8Array(32)));
  const channel = new BroadcastChannel(`toanwood:tone3000:${state}`);
  try {
    const challenge = base64url(new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(verifier))));
    signal.throwIfAborted();
    const url = new URL(`${API}/oauth/authorize`);
    url.search = new URLSearchParams({
      client_id: CLIENT_ID, redirect_uri: CALLBACK, response_type: "code", state,
      code_challenge: challenge, code_challenge_method: "S256", menubar: "true",
    });
    if (selection) {
      const { gears, format } = SLOTS[selection.slot];
      url.searchParams.set("prompt", "select_tone");
      url.searchParams.set("gears", gears.join("_"));
      url.searchParams.set("format", format);
      url.searchParams.set("preview", "true");
      if (format === "nam") url.searchParams.set("architecture", selection.architecture);
    }
    const callback = await new Promise((resolve, reject) => {
      const timeout = setTimeout(() => finish(new Error("TONE3000 sign-in timed out.")), 300000);
      const cancel = () => finish(signal.reason);
      function finish(error, data) {
        clearTimeout(timeout);
        signal.removeEventListener("abort", cancel);
        channel.onmessage = null;
        if (error) reject(error);
        else resolve(data);
      }
      signal.addEventListener("abort", cancel, { once: true });
      channel.onmessage = ({ data }) => { if (data?.state === state) finish(null, data); };
      popup.location.replace(url.href);
    });
    if (callback.code) {
      const tokens = await exchange({ grant_type: "authorization_code", code: callback.code, code_verifier: verifier, redirect_uri: CALLBACK });
      signal.throwIfAborted();
      remember(tokens);
    }
    if (callback.canceled) return null;
    if (callback.error || !callback.code) throw new Error("TONE3000 sign-in did not finish.");
    return /^\d+$/.test(callback.toneId) ? callback.toneId : null;
  } finally {
    channel.close();
    popup.close();
  }
}

function fits(tone, slot) {
  const { gears, format } = SLOTS[slot];
  return tone.format === format && gears.includes(tone.gear === "full-rig" ? "amp-cab" : tone.gear);
}

async function feed(slot, name, page) {
  const { gears } = SLOTS[slot];
  const all = name === "trending" || name !== "latest" && gears.length === 1
    ? await Promise.all(gears.map(gear => api(`/tones/${name}`, name === "trending" ? { gear } : { gear, page, page_size: 100 })))
    : [await api(`/tones/${name}`, name === "latest" ? {} : { page, page_size: 100 })];
  return {
    data: all.flatMap(result => result.data).filter(tone => fits(tone, slot)),
    more: all.some(result => page < result.total_pages),
  };
}

function models(tone, architecture, page = 1, pageSize = 300) {
  const params = { tone_id: tone.id, page, page_size: pageSize };
  if (tone.format === "nam") params.architecture = architecture;
  return api("/models", params);
}

async function download(tone, model) {
  const url = toneUrl(model.model_url);
  if (!url) throw new Error("TONE3000 returned an invalid download address.");
  const response = await authorized(url);
  const reader = response.body.getReader();
  const chunks = [];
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

export const browserCatalog = {
  session: async () => ({ user: login() ? await api("/user") : null }),
  authorize,
  feed,
  tone: id => api(`/tones/${id}`),
  models,
  download,
  signout: async () => remember(null),
};

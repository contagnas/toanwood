import { useEffect, useRef, useState } from "react";
import { GEAR_LABELS, SLOTS, httpsUrl } from "./tone3000.js";

const feeds = [["trending", "Trending"], ["latest", "Latest"], ["favorited", "Favorites"], ["created", "Created"], ["downloaded", "Downloaded"]];
const wait = ms => new Promise(resolve => setTimeout(resolve, ms));

function Picture({ url, className }) {
  const src = httpsUrl(url);
  return <span className={className}>{src && <img src={src} alt="" loading="lazy" referrerPolicy="no-referrer" />}</span>;
}

function ToneInfo({ tone, children }) {
  return <div className="catalog-tone-info">
    {children}
    <span className="catalog-meta">{GEAR_LABELS[tone.gear] ?? tone.gear} · {tone.format.toUpperCase()}</span>
    <span className="catalog-creator"><Picture url={tone.user.avatar_url} className="catalog-avatar" />@{tone.user.username}</span>
  </div>;
}

function Choose({ label, busy, action }) {
  return <div className="catalog-actions">
    <button type="button" disabled={busy} aria-label={`Demo ${label}`} onClick={() => action(false)}>Demo</button>
    <button type="button" disabled={busy} aria-label={`Select ${label}`} onClick={() => action(true)}>Select</button>
  </div>;
}

function ToneRow({ tone, busy, open, selectModel, variants }) {
  const picker = useRef();
  const [list, setList] = useState([]);
  const [more, setMore] = useState(false);
  const [selected, setSelected] = useState("");
  async function load(next = false) {
    const result = await variants(tone, next);
    setList(result.data);
    setMore(result.more);
    return result.data;
  }
  useEffect(() => {
    const observer = new IntersectionObserver(entries => {
      if (entries.some(entry => entry.isIntersecting)) {
        observer.disconnect();
        load().catch(() => {});
      }
    }, { root: picker.current.closest("dialog"), rootMargin: "80px" });
    observer.observe(picker.current);
    return () => observer.disconnect();
  }, [tone.id, variants]);

  return <li className="catalog-item">
    <Picture url={tone.images?.[0]} className="catalog-cover" />
    <ToneInfo tone={tone}><button type="button" className="catalog-tone-title" disabled={busy} onClick={() => open(tone)}>{tone.title}</button></ToneInfo>
    <div className="catalog-variant-controls">
      <select className="catalog-variant-picker" ref={picker} aria-label={`Variant of ${tone.title}`}
        value={selected || String(list[0]?.id ?? "")} disabled={busy}
        onFocus={() => load().catch(() => {})}
        onChange={event => {
          if (event.target.value === "more") load(true).catch(() => {});
          else setSelected(event.target.value);
        }}>
        {!list.length && <option value="">First variant</option>}
        {list.map(model => <option key={model.id} value={model.id}>{model.name}</option>)}
        {more && <option value="more">Load more variants…</option>}
      </select>
      <Choose busy={busy} label={`the chosen variant of ${tone.title}`} action={close =>
        selectModel(tone, async () => {
          const models = await load();
          return models.find(model => String(model.id) === selected) ?? models[0];
        }, close)} />
    </div>
  </li>;
}

export function Catalog({ engine, slot, source, onClose }) {
  const dialog = useRef();
  const abort = useRef(new AbortController());
  const cached = useRef(new Map());
  const lastApplied = useRef();
  const target = useRef(engine.store.get());
  const service = engine.catalog;
  const [user, setUser] = useState(null);
  const [feed, setFeed] = useState("trending");
  const [architecture, setArchitecture] = useState("2");
  const [entries, setEntries] = useState([]);
  const [opened, setOpened] = useState(null);
  const [models, setModels] = useState([]);
  const [page, setPage] = useState(0);
  const [more, setMore] = useState(false);
  const [busy, setBusy] = useState(true);
  const [status, setStatus] = useState("Loading…");

  function variantReader(version) {
    return async (tone, next = false) => {
      const key = `${tone.id}:${version}`;
      let list = cached.current.get(key);
      if (!list) {
        list = { data: [], page: 0, more: true };
        cached.current.set(key, list);
      }
      if ((!list.page || next) && list.more) {
        list.pending ??= service.models(tone, version, list.page + 1).then(result => {
          list.data = [...list.data, ...result.data];
          list.page++;
          list.more = list.page < (result.total_pages || 1);
        }).finally(() => { list.pending = undefined; });
        await list.pending;
      }
      return list;
    };
  }
  const readVariants = useRef({ version: architecture, read: variantReader(architecture) });
  if (readVariants.current.version !== architecture) readVariants.current = { version: architecture, read: variantReader(architecture) };

  async function loadFeed(name, reset = true) {
    let number = reset ? 0 : page;
    let data = reset ? [] : [...entries];
    let result;
    do {
      result = await service.feed(slot, name, ++number);
      if (abort.current.signal.aborted) return;
      const seen = new Set(data.map(tone => tone.id));
      for (const tone of result.data) {
        if (seen.has(tone.id)) continue;
        seen.add(tone.id);
        data.push(tone);
      }
    } while (!data.length && result.more);
    setOpened(null);
    setEntries([...data]);
    setPage(number);
    setMore(result.more);
    setStatus(data.length ? "" : "No matching tones in this list. Search on TONE3000 for more.");
  }

  async function loadTone(tone, version = architecture, next = false) {
    const result = await variantReader(version)(tone, next);
    if (abort.current.signal.aborted) return;
    setOpened(tone);
    setModels(result.data);
    setMore(result.more);
    setStatus(result.data.length ? "" : "No matching variants in this tone.");
  }

  async function run(task, message = "Loading…") {
    setBusy(true);
    setStatus(message);
    try { await task(); }
    catch (error) { if (!abort.current.signal.aborted) setStatus(error.message); }
    finally { if (!abort.current.signal.aborted) setBusy(false); }
  }

  async function showAccount(toneId) {
    let account = await service.session();
    while (account.busy && !abort.current.signal.aborted) {
      await wait(250);
      account = await service.session();
    }
    if (abort.current.signal.aborted) return;
    setUser(account.user);
    if (!account.user) return setStatus(account.error ?? "");
    if (toneId) await loadTone(await service.tone(toneId));
    else await loadFeed(feed);
  }

  useEffect(() => {
    dialog.current.showModal();
    run(() => showAccount(source?.toneId));
    return () => abort.current.abort();
  }, []);

  function connect(search) {
    run(async () => {
      const selection = search ? { slot, architecture } : undefined;
      const id = await service.authorize(abort.current.signal, selection);
      await showAccount(id);
    }, "Finish in the TONE3000 window.");
  }

  function useModel(tone, getModel, close) {
    run(async () => {
      const model = await getModel();
      if (!model) throw new Error("This tone has no matching variants.");
      if (lastApplied.current !== model.id && !abort.current.signal.aborted) {
        await engine.applyTone(slot, tone, model, target.current);
        lastApplied.current = model.id;
      }
      if (abort.current.signal.aborted) return;
      setStatus(`${model.name} loaded into ${SLOTS[slot].label}.`);
      if (close) onClose();
    });
  }

  return <dialog ref={dialog} className="catalog" aria-labelledby="catalog-title"
    onCancel={event => { event.preventDefault(); onClose(); }}>
    <header className="catalog-head">
      <div><img className="catalog-logo" src="./tone3000-logo.png" alt="TONE3000" />
        <h2 id="catalog-title">{SLOTS[slot].label} · TONE3000</h2></div>
      <button type="button" autoFocus onClick={onClose}>Close</button>
    </header>
    {!user ? <div className="catalog-splash">
      <p>Browse community NAM captures and impulse responses from TONE3000 and load them into your rig.</p>
      <button type="button" className="primary" disabled={busy} onClick={() => connect(false)}>Connect to TONE3000</button>
    </div> : <>
      <div className="catalog-toolbar">
        <div className="catalog-account">
          <span className="catalog-profile"><Picture url={user.avatar_url} className="catalog-avatar" />@{user.username}</span>
          <button type="button" disabled={busy} onClick={() => run(async () => {
            await service.signout();
            setUser(null); setOpened(null); setStatus("");
            cached.current.clear();
          })}>Sign out</button>
        </div>
        <button type="button" className="primary" disabled={busy} onClick={() => connect(true)}>Search on TONE3000</button>
      </div>
      <div className="catalog-filters">
        {opened ? <button type="button" disabled={busy} onClick={() => run(() => loadFeed(feed))}>Back to tones</button> :
          <label>Feed <select value={feed} disabled={busy} onChange={event => {
            const name = event.target.value;
            setFeed(name); run(() => loadFeed(name));
          }}>{feeds.map(([name, label]) => <option key={name} value={name}>{label}</option>)}</select></label>}
        {SLOTS[slot].format === "nam" && <label>NAM architecture <select value={architecture} disabled={busy} onChange={event => {
          const version = event.target.value;
          setArchitecture(version);
          if (opened) run(() => loadTone(opened, version));
        }}><option value="2">A2</option><option value="1">A1</option></select></label>}
      </div>
      {opened ? <>
        <div className="catalog-detail">
          <Picture url={opened.images?.[0]} className="catalog-cover" />
          <ToneInfo tone={opened}><h3>{opened.title}</h3>
            {httpsUrl(opened.url) && <a href={httpsUrl(opened.url)} target="_blank" rel="noreferrer">View on TONE3000</a>}
          </ToneInfo>
        </div>
        {opened.description && <p className="catalog-description">{opened.description}</p>}
        <ul className="catalog-list">{models.map(model =>
          <li key={model.id} className="catalog-variant"><span>{model.name}</span>
            <Choose label={model.name} busy={busy} action={close => useModel(opened, () => model, close)} />
          </li>)}</ul>
      </> : <ul className="catalog-list">{entries.map(tone =>
        <ToneRow key={`${tone.id}:${architecture}`} tone={tone} busy={busy} variants={readVariants.current.read}
          open={tone => run(() => loadTone(tone))} selectModel={useModel} />)}</ul>}
      {more && <button type="button" disabled={busy} onClick={() =>
        run(() => opened ? loadTone(opened, architecture, true) : loadFeed(feed, false))}>Load more</button>}
    </>}
    <p id="catalog-status" role="status">{status}</p>
    <footer><a href="https://www.tone3000.com" target="_blank" rel="noreferrer">Powered by TONE3000</a></footer>
  </dialog>;
}

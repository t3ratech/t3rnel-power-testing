// Measures the page. Runs in an isolated world: it sees the page's elements, and the page's own scripts cannot see or
// change it. It reads; the only things it changes are the scroll position and an outline drawn for a screenshot.
globalThis.t3pt = (() => {
  const cut = (s, n) => {
    s = String(s ?? '');
    return s.length > n ? s.slice(0, n) + '…' : s;
  };
  const squash = (s) => String(s ?? '').replace(/\s+/g, ' ').trim();
  const root = () => document.scrollingElement || document.documentElement;
  const wait = (ms) => new Promise((done) => setTimeout(done, ms));

  const pageRect = (r) => ({ x: r.left + scrollX, y: r.top + scrollY, w: r.width, h: r.height });

  // Seen by a visitor: has a size, is not transparent, not outside the page and not cut off by a box around it.
  const shown = (el) => {
    if (!el.isConnected || !el.checkVisibility({ opacityProperty: true, visibilityProperty: true, contentVisibilityAuto: true })) return false;
    const r = el.getBoundingClientRect();
    if (r.width < 3 || r.height < 3) return false;
    let left = r.left, top = r.top, right = r.right, bottom = r.bottom;
    if (right + scrollX <= 0 || bottom + scrollY <= 0 || left + scrollX >= Math.max(root().scrollWidth, innerWidth)) return false;
    for (let p = el; p && p !== document.body && p !== document.documentElement; p = p.parentElement) {
      const s = getComputedStyle(p);
      if (s.clipPath !== 'none' && /inset\((50|100)%/.test(s.clipPath)) return false;
      if (s.clip !== 'auto' && s.position === 'absolute') return false;
      if (p !== el && /hidden|clip/.test(s.overflowX + s.overflowY)) {
        const b = p.getBoundingClientRect();
        left = Math.max(left, b.left); right = Math.min(right, b.right);
        top = Math.max(top, b.top); bottom = Math.min(bottom, b.bottom);
        if (right - left < 2 || bottom - top < 2) return false;
      }
    }
    return true;
  };

  // Where the element is, told by position only, because ids and classes often change between two loads. One string
  // for the document and one more for every shadow root on the way: "html:1>body:1>div:3".
  const path = (el) => {
    const out = [];
    let steps = [];
    for (let e = el; e; ) {
      let n = 1;
      for (let s = e.previousElementSibling; s; s = s.previousElementSibling) if (s.localName === e.localName) n++;
      steps.unshift(`${e.localName}:${n}`);
      if (e.parentNode instanceof ShadowRoot) {
        out.unshift(steps.join('>'));
        steps = [];
        e = e.parentNode.host;
      } else e = e.parentElement;
    }
    out.unshift(steps.join('>'));
    return out;
  };
  const find = (parts) => {
    let at = document, el = null;
    for (const part of parts) {
      for (const step of part.split('>')) {
        const cutAt = step.lastIndexOf(':');
        let n = +step.slice(cutAt + 1);
        el = [...(at?.children ?? [])].find((c) => c.localName === step.slice(0, cutAt) && --n === 0) ?? null;
        if (!el) return null;
        at = el;
      }
      at = el.shadowRoot;
    }
    return el;
  };

  const openTag = (el) => {
    const attributes = [...el.attributes].map((a) => (a.value === '' ? ` ${a.name}` : ` ${a.name}="${cut(a.value, 160).replace(/"/g, '&quot;')}"`));
    return cut(`<${el.localName}${attributes.join('')}>`, 900);
  };

  const place = (el) => {
    const near = el.closest('dialog,[role=dialog],nav,[role=navigation],header,[role=banner],footer,[role=contentinfo],form');
    if (!near) return '';
    const role = near.getAttribute('role');
    if (near.localName === 'dialog' || role === 'dialog') return 'pop-up';
    if (near.localName === 'nav' || role === 'navigation') return near.closest('footer') ? 'footer' : 'menu';
    if (near.localName === 'header' || role === 'banner') return near.closest('article,section') ? '' : 'page header';
    if (near.localName === 'footer' || role === 'contentinfo') return near.closest('article,section') ? '' : 'footer';
    return near.localName === 'form' ? 'form' : '';
  };

  // The best clue to what a nameless control is for, taken from its own code.
  const clue = (el) => {
    const icon = el.querySelector('svg use');
    const from = [
      el.querySelector('svg title')?.textContent,
      (icon?.getAttribute('href') || icon?.getAttribute('xlink:href') || '').split('#')[1],
      ...[el, ...el.querySelectorAll('i,span,svg,img')].slice(0, 6).flatMap((e) =>
        [...e.classList].map((c) => /^(?:fa|bi|icon|mdi|ti|ri|lucide|las|feather|material-symbols|swiper|slick|carousel)[-_]+(?!solid|brands|regular|lg|sm|xs|2x|fw|icon$|outlined)([a-z][\w-]{2,})$/i.exec(c)?.[1])),
      el.id,
      el.getAttribute('data-testid'),
      el.getAttribute('data-action'),
      el.getAttribute('name'),
      ...[...el.classList].filter((c) => /toggle|menu|close|search|cart|next|prev|arrow|play|share|submit|burger|open/i.test(c)),
    ];
    const good = from.map(squash).find((s) => s && s.length <= 40 && !/\d{3,}|^[a-z]{0,2}\d|[:{}[\]]|__\w+$/.test(s));
    return good ? good.replace(/[-_]+/g, ' ').trim() : '';
  };

  const describe = (el) => ({
    path: path(el),
    tag: el.localName,
    open: openTag(el),
    html: cut(squash(openTag(el) + el.innerHTML.slice(0, 1200)) + (/^(img|input|br|hr)$/.test(el.localName) ? '' : `</${el.localName}>`), 1600),
    text: cut(squash(el.innerText ?? el.textContent), 160),
    place: place(el),
    clue: clue(el),
    href: el.localName === 'a' && el.href ? String(el.href) : '',
    kind: String(el.type ?? ''),
    placeholder: cut(el.getAttribute('placeholder') ?? '', 80),
    field: cut(el.getAttribute('name') ?? '', 80),
    shown: shown(el),
    disabled: !!el.closest('[disabled],[aria-disabled=true],[inert]'),
    hidden: !!el.closest('[aria-hidden=true]'),
    hasAlt: el.hasAttribute('alt'),
    inControl: !!el.closest('a,button,[role=button]') && !/^(a|button)$/.test(el.localName),
    rect: pageRect(el.getBoundingClientRect()),
  });

  const canvas = new OffscreenCanvas(1, 1).getContext('2d', { willReadFrequently: true });
  const colours = new Map();
  // Any CSS colour as [red, green, blue, opacity]. Chrome itself does the conversion.
  const colour = (css) => {
    let c = colours.get(css);
    if (!c) {
      const plain = /^rgba?\(([\d.]+), ([\d.]+), ([\d.]+)(?:, ([\d.]+))?\)$/.exec(css);
      if (plain) c = [+plain[1], +plain[2], +plain[3], plain[4] === undefined ? 1 : +plain[4]];
      else {
        canvas.clearRect(0, 0, 1, 1);
        canvas.fillStyle = '#000';
        canvas.fillStyle = css;
        canvas.fillRect(0, 0, 1, 1);
        const d = canvas.getImageData(0, 0, 1, 1).data;
        c = [d[0], d[1], d[2], d[3] / 255];
      }
      colours.set(css, c);
    }
    return c;
  };

  const texts = (scope) => {
    const walker = document.createTreeWalker(scope, NodeFilter.SHOW_TEXT);
    const out = [];
    for (let n = walker.nextNode(); n && out.length < 4000; n = walker.nextNode()) if (/\S/.test(n.data) && n.parentElement) out.push(n);
    return out;
  };

  // Text and the colours it stands on, one entry per combination of colours and size. Text over a picture, faded or
  // blended text, and text that is still moving are left out: their contrast cannot be computed.
  const textStyles = () => {
    const moving = new Set(document.getAnimations().filter((a) => a.playState === 'running').map((a) => a.effect?.target).filter(Boolean));
    const styles = new Map();
    const done = new Set();
    for (const node of texts(document.body)) {
      const el = node.parentElement;
      if (done.has(el)) continue;
      done.add(el);
      const words = squash(node.data);
      if (!/[\p{L}\p{N}]{2}/u.test(words) || !shown(el)) continue;
      if (el.closest('[disabled],[aria-disabled=true],[inert],[aria-hidden=true],svg,select,option,noscript,[class*=logo i],[id*=logo i]')) continue;
      const own = getComputedStyle(el);
      if (own.textShadow !== 'none' || own.backgroundClip === 'text' || own.webkitTextStrokeWidth !== '0px') continue;
      const layers = [];
      let usable = true;
      for (let p = el; p; p = p.parentElement) {
        const s = p === el ? own : getComputedStyle(p);
        if (moving.has(p) || +s.opacity < 1 || s.filter !== 'none' || s.mixBlendMode !== 'normal' || s.backdropFilter !== 'none' || s.maskImage !== 'none') { usable = false; break; }
        const last = layers[layers.length - 1];
        if (last && last[3] >= 1) continue;
        if (s.backgroundImage !== 'none') { usable = false; break; }
        const c = colour(s.backgroundColor);
        if (c[3] > 0) layers.push(c);
      }
      if (!usable) continue;
      const ink = colour(own.webkitTextFillColor || own.color);
      const px = parseFloat(own.fontSize);
      const bold = +own.fontWeight >= 700;
      const key = JSON.stringify([ink, layers, px, bold]);
      let style = styles.get(key);
      if (!style) {
        if (styles.size >= 300) continue;
        styles.set(key, (style = { ink, layers, px, bold, count: 0, samples: [] }));
      }
      style.count++;
      if (style.samples.length < 4) style.samples.push(el);
    }
    return [...styles.values()].map((s) => ({ ...s, samples: s.samples.map(describe) }));
  };

  // What stays in place while the page scrolls under it, such as a cookie notice, lies next to a link only by chance.
  const layers = [];
  const layer = (el) => {
    for (let p = el; p; p = p.parentElement) {
      if (!/fixed|sticky/.test(getComputedStyle(p).position)) continue;
      if (!layers.includes(p)) layers.push(p);
      return layers.indexOf(p) + 1;
    }
    return 0;
  };

  const controls = () => {
    const all = document.querySelectorAll('a[href],button,input:not([type=hidden]),select,textarea,summary,[role=button],[role=link],[role=tab],[role=menuitem]');
    const out = [];
    for (const el of all) {
      if (out.length >= 600) break;
      if (el.parentElement?.closest('a[href],button,[role=button]') || !shown(el)) continue;
      const s = getComputedStyle(el);
      if (s.pointerEvents === 'none') continue;
      // What can be hit: the element, what is inside it, and the label that belongs to it.
      const boxes = [el, ...[...el.querySelectorAll('*')].slice(0, 30), ...(el.labels ?? [])]
        .map((e) => e.getBoundingClientRect()).filter((r) => r.width > 0 && r.height > 0);
      const left = Math.min(...boxes.map((r) => r.left)), top = Math.min(...boxes.map((r) => r.top));
      const right = Math.max(...boxes.map((r) => r.right)), bottom = Math.max(...boxes.map((r) => r.bottom));
      let inText = false;
      if (s.display.startsWith('inline')) {
        let block = el.parentElement;
        while (block && getComputedStyle(block).display === 'inline') block = block.parentElement;
        inText = !!block && [...block.childNodes].some((n) => n.nodeType === 3 && /[\p{L}\p{N}]{2}/u.test(n.data));
      }
      const plainBox = /^(checkbox|radio)$/.test(el.type) && s.appearance !== 'none';
      out.push({ el, rect: { x: left + scrollX, y: top + scrollY, w: right - left, h: bottom - top }, layer: layer(el), exempt: inText || plainBox });
    }
    return out.map(({ el, rect, layer, exempt }) => {
      const small = rect.w < 24 || rect.h < 24;
      return { rect, layer, exempt, about: small && !exempt ? describe(el) : null };
    });
  };

  // What sticks out to the right of the screen, the outermost elements first.
  const wide = () => {
    const width = document.documentElement.clientWidth;
    const styles = [document.documentElement, document.body].filter(Boolean).map((e) => getComputedStyle(e).overflowX);
    const out = [];
    if (root().scrollWidth > width + 1 && !styles.some((s) => /hidden|clip/.test(s))) {
      const all = document.body.querySelectorAll('*');
      const sticksOut = (e) => e.getBoundingClientRect().right + scrollX > width + 8;
      for (let i = 0; i < all.length && i < 8000 && out.length < 20; i++) {
        const el = all[i];
        if (!sticksOut(el) || (el.parentElement !== document.body && sticksOut(el.parentElement)) || !shown(el)) continue;
        let held = false;
        for (let p = el.parentElement; p && p !== document.body; p = p.parentElement) if (getComputedStyle(p).overflowX !== 'visible') held = true;
        if (!held && getComputedStyle(el).position !== 'fixed') out.push(describe(el));
      }
      out.sort((a, b) => b.rect.x + b.rect.w - a.rect.x - a.rect.w);
    }
    return { screen: width, page: root().scrollWidth, culprits: out.slice(0, 3) };
  };

  const pictures = async () => {
    const out = [];
    for (const el of [...document.images].slice(0, 300)) {
      const src = el.currentSrc || el.src;
      if (!src) continue;
      const r = el.getBoundingClientRect();
      let broken = false;
      if (el.complete && el.naturalWidth === 0) broken = await Promise.race([el.decode().then(() => false, () => true), wait(500).then(() => false)]);
      const inView = el.checkVisibility({ opacityProperty: true, visibilityProperty: true });
      const noAlt = !el.hasAttribute('alt') && !el.closest('[aria-hidden=true]') && !/^(none|presentation)$/.test(el.getAttribute('role') ?? '')
        && !el.getAttribute('aria-label') && !el.getAttribute('aria-labelledby') && !el.title;
      const bigEnough = r.width >= 8 && r.height >= 8 && shown(el);
      out.push({
        src: cut(src, 2000), broken: broken && inView, naturalWidth: el.naturalWidth, naturalHeight: el.naturalHeight,
        noAlt: noAlt && bigEnough && !broken, about: (broken && inView) || (noAlt && bigEnough) || r.width * r.height > 40000 ? describe(el) : null,
      });
    }
    return out;
  };

  const suspects = () => {
    const out = [];
    for (const node of texts(document.body)) {
      if (out.length >= 40) break;
      if (!/undefined|\bNaN\b|\bnull\b|\[object |lorem ipsum|\{\{|\$\{|<%/i.test(node.data)) continue;
      const el = node.parentElement;
      if (el.closest('code,pre,kbd,samp,script,style,textarea,template,noscript,[contenteditable]') || !shown(el)) continue;
      out.push({ text: cut(squash(node.data), 300), about: describe(el) });
    }
    return out;
  };

  const meta = (name) => document.querySelector(`meta[name="${name}" i]`)?.getAttribute('content') ?? null;

  const links = () => [...document.links].slice(0, 800).filter((a) => /^https?:$/.test(a.protocol)).map((a) => ({
    url: cut(a.href, 2000),
    text: cut(squash(a.innerText || a.getAttribute('aria-label') || a.querySelector('img')?.alt || ''), 80),
    menu: !!a.closest('nav,header,footer,[role=navigation]'),
    shown: shown(a),
    download: a.hasAttribute('download'),
  }));

  const forms = () => [...document.querySelectorAll('input[type="password" i], input[type="email" i]')].filter(shown).slice(0, 10).map((el) => {
    const form = el.closest('form');
    return {
      kind: el.type,
      method: (form?.getAttribute('method') ?? '').toLowerCase(),
      action: cut(form?.getAttribute('action') ? new URL(form.getAttribute('action'), location.href).href : '', 2000),
      about: describe(el),
    };
  });

  // Speed, read before anything scrolls.
  const speed = async () => {
    const entries = (type) => new Promise((done) => {
      try {
        const seen = [];
        new PerformanceObserver((list) => seen.push(...list.getEntries())).observe({ type, buffered: true });
        setTimeout(() => done(seen), 150);
      } catch { done([]); }
    });
    const [paints, shifts, tasks] = await Promise.all([entries('largest-contentful-paint'), entries('layout-shift'), entries('longtask')]);
    const nav = performance.getEntriesByType('navigation')[0];
    const last = paints.at(-1);
    const lcp = last ? last.renderTime || last.loadTime || last.startTime : 0;
    // Shifts close together count as one jump: at most a second apart, at most five seconds long.
    let worst = 0, sum = 0, start = 0, before = 0, moved = [];
    let group = [];
    for (const s of shifts.filter((s) => !s.hadRecentInput)) {
      if (s.startTime - before > 1000 || s.startTime - start > 5000) { sum = 0; start = s.startTime; group = []; }
      before = s.startTime;
      sum += s.value;
      group.push(s);
      if (sum > worst) { worst = sum; moved = [...group]; }
    }
    const nodes = moved.sort((a, b) => b.value - a.value).flatMap((s) => (s.sources ?? []).map((x) => x.node)).map((n) => (n?.nodeType === 3 ? n.parentElement : n)).filter((n) => n?.isConnected);
    const src = last?.url ? performance.getEntriesByName(last.url)[0] : null;
    return {
      lcp, firstByte: nav?.responseStart ?? 0,
      busy: tasks.filter((t) => t.startTime < lcp).reduce((n, t) => n + t.duration, 0),
      lcpUrl: cut(last?.url ?? '', 2000), lcpFileStart: src?.startTime ?? 0, lcpFileEnd: src?.responseEnd ?? 0,
      lcpElement: last?.element?.isConnected ? describe(last.element) : null,
      shift: worst, moved: nodes[0] ? describe(nodes[0]) : null,
      blocking: performance.getEntriesByType('resource').filter((r) => r.renderBlockingStatus === 'blocking').map((r) => cut(r.name, 300)).slice(0, 5),
    };
  };

  // Scroll to the end like a visitor does, so that pictures that wait for that are loaded.
  const scrollThrough = async () => {
    const step = Math.max(300, innerHeight * 0.8);
    for (let y = 0, n = 0; y < root().scrollHeight && n < 25; y += step, n++) {
      scrollTo({ top: y, behavior: 'instant' });
      await wait(80);
    }
    scrollTo({ top: 0, behavior: 'instant' });
    await wait(300);
  };

  const read = async () => {
    const h1 = document.querySelector('h1');
    return {
      url: location.href,
      title: cut(document.title, 400),
      description: meta('description'),
      robots: meta('robots') ?? '',
      viewport: meta('viewport'),
      csp: !!document.querySelector('meta[http-equiv="content-security-policy" i]'),
      canonical: cut(document.querySelector('link[rel="canonical" i]')?.href ?? '', 2000),
      lang: squash(document.documentElement.lang || document.documentElement.getAttribute('xml:lang')),
      htmlTag: openTag(document.documentElement),
      h1: cut(squash(h1?.innerText), 200),
      text: cut(document.body?.innerText ?? '', 60000),
      code: document.querySelectorAll('pre,code').length,
      seen: document.querySelectorAll('img,canvas,video,svg,iframe,object,embed').length,
      wide: wide(),
      controls: controls(),
      styles: textStyles(),
      pictures: await pictures(),
      suspects: suspects(),
      links: links(),
      forms: forms(),
    };
  };

  // Brings an element to the middle of the screen and tells where its text is now.
  const show = (parts) => {
    const el = find(parts);
    if (!el || !shown(el)) return null;
    el.scrollIntoView({ block: 'center', inline: 'nearest', behavior: 'instant' });
    const line = texts(el).find((n) => n.parentElement === el);
    let r = el.getBoundingClientRect();
    if (line) {
      const range = document.createRange();
      range.selectNodeContents(line);
      r = range.getClientRects()[0] ?? r;
    }
    const x = Math.max(0, r.left), y = Math.max(0, r.top);
    const w = Math.min(innerWidth, r.right) - x, h = Math.min(innerHeight, r.bottom) - y;
    return w > 2 && h > 2 ? { x: x + scrollX, y: y + scrollY, w, h } : null;
  };

  let mark = null;
  const outline = (parts, edge) => {
    const el = find(parts);
    if (!el) return null;
    el.scrollIntoView({ block: 'center', inline: 'nearest', behavior: 'instant' });
    const r = el.getBoundingClientRect();
    if (r.bottom < 0 || r.top > innerHeight) return null;
    const over = document.elementFromPoint(Math.min(innerWidth - 2, Math.max(1, r.left + r.width / 2)), Math.min(innerHeight - 2, Math.max(1, r.top + r.height / 2)));
    // Something lies on top of it, a cookie notice for example: a picture would show the wrong thing.
    if (over && !el.contains(over) && !over.contains(el) && getComputedStyle(over).position === 'fixed') return null;
    mark = document.createElement('div');
    // In the coordinates of the page: a picture that reaches beyond the screen moves everything that is fixed to it.
    mark.style.cssText = `all:initial;position:absolute;left:${scrollX}px;top:${scrollY}px;width:${innerWidth}px;height:${innerHeight}px;z-index:2147483647;pointer-events:none`;
    const box = document.createElement('div');
    box.style.cssText = `all:initial;position:absolute;left:${r.left - 5}px;top:${r.top - 5}px;width:${r.width + 4}px;height:${r.height + 4}px;border:3px solid #e11d48;border-radius:4px;box-shadow:0 0 0 2px #fff`;
    mark.append(box);
    if (edge) {
      const line = document.createElement('div');
      line.style.cssText = `all:initial;position:absolute;left:${edge}px;top:0;height:100%;border-left:3px dashed #e11d48`;
      mark.append(line);
    }
    document.documentElement.append(mark);
    return { x: scrollX, y: scrollY, w: innerWidth, h: innerHeight };
  };
  const clear = () => { mark?.remove(); mark = null; };

  return { read, speed, scrollThrough, show, outline, clear, describe };
})();

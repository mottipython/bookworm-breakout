'use strict';

const REPO = 'mottipython/bookworm-breakout';
const FILES = {
  win: 'bookworm-breakout-setup-x86_64.exe',
  winZip: 'bookworm-breakout-windows-x86_64.zip',
  macArm: 'Bookworm-Breakout-aarch64.dmg',
  macIntel: 'Bookworm-Breakout-x86_64.dmg',
  macArmZip: 'bookworm-breakout-macos-aarch64.zip',
  macIntelZip: 'bookworm-breakout-macos-x86_64.zip',
  rpmX: 'bookworm-breakout-{v}-1.x86_64.rpm',
  rpmArm: 'bookworm-breakout-{v}-1.aarch64.rpm',
  debX: 'bookworm-breakout_{v}-1_amd64.deb',
  debArm: 'bookworm-breakout_{v}-1_arm64.deb',
  aiX: 'Bookworm_Breakout-x86_64.AppImage',
  aiArm: 'Bookworm_Breakout-aarch64.AppImage',
};

// Which system is this? platform and arch come from userAgentData when the browser has it.
function detect(ua, platform, arch, touch) {
  const p = (platform || '').toLowerCase();
  if (/android|iphone|ipod/i.test(ua) || p === 'android' || p === 'ios') return { os: 'mobile' };
  if (/ipad/i.test(ua) || (/macintosh/i.test(ua) && touch > 1)) return { os: 'mobile' };
  if (p === 'windows' || /windows/i.test(ua)) return { os: 'windows' };
  if (p === 'chrome os' || p === 'chromeos' || /cros/i.test(ua)) return { os: 'chromebook' };
  if (p === 'macos' || /mac os x|macintosh/i.test(ua)) {
    // Safari and Firefox report Intel on every Mac, so only a hint of "x86" counts as Intel.
    return { os: 'mac', arm: arch !== 'x86' };
  }
  if (p === 'linux' || /linux|x11/i.test(ua)) {
    const arm = arch === 'arm' || /aarch64|arm64|armv8/i.test(ua);
    const distro = /fedora|nobara|red hat|centos/i.test(ua) ? 'rpm' : /ubuntu|debian|mint/i.test(ua) ? 'deb' : 'appimage';
    return { os: 'linux', arm, distro };
  }
  return { os: 'other' };
}

// The hero button: [main, alt] as { key, label }, or null to send people to the install section.
function pick(d) {
  if (d.os === 'windows') return [{ key: 'win', label: 'Download for Windows' }];
  if (d.os === 'mac') {
    const silicon = { key: 'macArm', label: 'Download for Apple silicon Mac' };
    const intel = { key: 'macIntel', label: 'Download for Intel Mac' };
    return d.arm ? [silicon, intel] : [intel, silicon];
  }
  if (d.os === 'linux') {
    const a = d.arm ? 'Arm' : 'X';
    const kind = { rpm: ['rpm', 'Fedora (.rpm)'], deb: ['deb', 'Debian/Ubuntu (.deb)'], appimage: ['ai', 'Linux (AppImage)'] }[d.distro];
    return [{ key: kind[0] + a, label: 'Download for ' + kind[1] + (d.arm ? ', ARM' : '') }];
  }
  return null;
}

if (typeof module !== 'undefined') module.exports = { detect, pick, FILES };

if (typeof document !== 'undefined') {
  const root = document.documentElement;
  root.classList.add('js');
  const calm = matchMedia('(prefers-reduced-motion: reduce)').matches;
  const $ = (s) => document.querySelector(s);
  const links = {};
  let version = '1.5.0';
  const fileName = (key) => FILES[key].replace('{v}', version);
  const urlFor = (key) => links[key] || `https://github.com/${REPO}/releases/download/v${version}/${fileName(key)}`;

  let choice = null;
  function paintButton() {
    if (!choice) return;
    const main = $('#dl-main');
    main.href = urlFor(choice[0].key);
    main.textContent = choice[0].label;
    const alt = $('#dl-alt');
    if (choice[1]) {
      alt.href = urlFor(choice[1].key);
      alt.textContent = choice[1].label.replace('Download for ', 'Or ');
      alt.hidden = false;
    }
  }

  function paintInstallLinks() {
    document.querySelectorAll('a[data-asset]').forEach((a) => {
      const key = a.dataset.asset;
      a.href = urlFor(key);
      const code = a.querySelector('code');
      if (code) code.textContent = fileName(key);
    });
    document.querySelectorAll('.ver').forEach((s) => { s.textContent = version; });
  }

  // Tabs: progressive, so without JavaScript every panel simply shows.
  const tabs = [...document.querySelectorAll('[role="tab"]')];
  function select(tab, focus) {
    tabs.forEach((t) => {
      const on = t === tab;
      t.setAttribute('aria-selected', on);
      t.tabIndex = on ? 0 : -1;
      document.getElementById(t.getAttribute('aria-controls')).hidden = !on;
    });
    if (focus) tab.focus();
  }
  tabs.forEach((t, i) => {
    t.addEventListener('click', () => select(t));
    t.addEventListener('keydown', (e) => {
      const step = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
      if (step) select(tabs[(i + step + tabs.length) % tabs.length], true);
      else if (e.key === 'Home') select(tabs[0], true);
      else if (e.key === 'End') select(tabs[tabs.length - 1], true);
      else return;
      e.preventDefault();
    });
  });
  $('.tabs').hidden = false;

  async function setup() {
    const uad = navigator.userAgentData;
    let arch = '';
    if (uad && uad.getHighEntropyValues) {
      try { arch = (await uad.getHighEntropyValues(['architecture'])).architecture; } catch (e) { /* no hint, fine */ }
    }
    const d = detect(navigator.userAgent, uad && uad.platform, arch, navigator.maxTouchPoints || 0);
    choice = pick(d);
    if (d.os === 'mobile') $('#dl-note').textContent = "It's a desktop app: grab it on your Windows, Mac or Linux computer.";
    select(document.getElementById('tab-' + ({ mac: 'mac', linux: 'linux', chromebook: 'chromebook' }[d.os] || 'windows')));
    if (choice) paintButton();
    else $('#dl-main').href = '#install';
  }
  setup();

  // Newest release, if GitHub answers; the 1.5.0 links stay otherwise.
  fetch(`https://api.github.com/repos/${REPO}/releases/latest`, { headers: { Accept: 'application/vnd.github+json' } })
    .then((r) => (r.ok ? r.json() : Promise.reject(r.status)))
    .then((rel) => {
      const v = String(rel.tag_name || '').replace(/^v/, '');
      if (!/^\d+\.\d+\.\d+$/.test(v)) return;
      const assets = new Map((rel.assets || []).map((a) => [a.name, a.browser_download_url]));
      const found = {};
      for (const key of Object.keys(FILES)) {
        const url = assets.get(FILES[key].replace('{v}', v));
        if (url && url.startsWith(`https://github.com/${REPO}/`)) found[key] = url;
      }
      if (!found.win && !found.macArm && !found.aiX) return;
      version = v;
      Object.assign(links, found);
      paintInstallLinks();
      paintButton();
    })
    .catch(() => {});

  // Sections pop in as they scroll into view.
  const pops = document.querySelectorAll('.pop');
  if (calm || !('IntersectionObserver' in window)) {
    pops.forEach((s) => s.classList.add('in'));
  } else {
    const io = new IntersectionObserver((entries) => {
      entries.forEach((e) => {
        if (e.isIntersecting) { e.target.classList.add('in'); io.unobserve(e.target); }
      });
    }, { rootMargin: '0px 0px -10% 0px' });
    pops.forEach((s) => io.observe(s));
  }

  // A little confetti on the way out.
  const colours = ['#ff9f43', '#2bd4c4', '#ff5c7a', '#f3eeff'];
  function confetti(el) {
    if (calm || !el.animate) return;
    const box = el.getBoundingClientRect();
    for (let i = 0; i < 28; i++) {
      const bit = document.createElement('span');
      bit.className = 'confetti';
      bit.style.left = box.left + box.width / 2 + 'px';
      bit.style.top = box.top + box.height / 2 + 'px';
      bit.style.background = colours[i % colours.length];
      document.body.append(bit);
      const angle = Math.random() * Math.PI * 2;
      const dist = 80 + Math.random() * 140;
      const x = Math.cos(angle) * dist;
      const y = Math.sin(angle) * dist - 60;
      bit.animate([
        { transform: 'translate(-50%, -50%) rotate(0)', opacity: 1 },
        { transform: `translate(${x}px, ${y + 160}px) rotate(${Math.random() * 720}deg)`, opacity: 0 },
      ], { duration: 900 + Math.random() * 500, easing: 'cubic-bezier(.2,.7,.4,1)' }).onfinish = () => bit.remove();
    }
  }
  ['#dl-main', '#dl-alt'].forEach((s) => $(s).addEventListener('click', (e) => confetti(e.currentTarget)));
}

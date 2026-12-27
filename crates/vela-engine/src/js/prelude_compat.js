/* ===================================================================
 * prelude_compat.js — APIs que a web moderna usa e o QuickJS nao traz.
 * Colado no fim do prelude.js pelo build (mesmo escopo: G, V, document).
 *   Intl (NumberFormat, DateTimeFormat, PluralRules, RelativeTimeFormat,
 *   Collator, ListFormat, Segmenter, DisplayNames) e toLocale*;
 *   CSSStyleSheet construivel + adoptedStyleSheets (Web Components);
 *   MessageChannel/BroadcastChannel; Worker (emulado na mesma thread);
 *   URL.createObjectURL + fetch de blob:/data:; CSS.supports de verdade.
 * =================================================================== */

/* ------------------------------------------------------------- Intl */
const __defLoc = () => (navigator.language || 'pt-BR');
const __lang = l => String(Array.isArray(l) ? (l[0] || __defLoc()) : (l || __defLoc())).replace('_', '-');
const __base = l => __lang(l).toLowerCase().split('-')[0];
const __commaDecimal = l => ['pt', 'es', 'de', 'fr', 'it', 'nl', 'ru', 'pl', 'tr', 'sv', 'da', 'nb', 'fi', 'cs', 'id', 'ro', 'uk', 'el', 'hu'].includes(__base(l));
const __sep = l => {
  const b = __base(l);
  if (b === 'fr' || b === 'ru' || b === 'pl' || b === 'sv' || b === 'fi' || b === 'cs' || b === 'uk' || b === 'nb') return { dec: ',', grp: ' ' };
  if (__lang(l).toLowerCase() === 'de-ch') return { dec: '.', grp: '’' };
  return __commaDecimal(l) ? { dec: ',', grp: '.' } : { dec: '.', grp: ',' };
};
const __CUR = { BRL: 'R$', USD: '$', EUR: '€', GBP: '£', JPY: '¥', CNY: 'CN¥', ARS: '$', MXN: '$', CAD: 'CA$', AUD: 'A$', CHF: 'CHF', INR: '₹', KRW: '₩' };
const __MONTHS = {
  pt: ['janeiro', 'fevereiro', 'março', 'abril', 'maio', 'junho', 'julho', 'agosto', 'setembro', 'outubro', 'novembro', 'dezembro'],
  en: ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'],
  es: ['enero', 'febrero', 'marzo', 'abril', 'mayo', 'junio', 'julio', 'agosto', 'septiembre', 'octubre', 'noviembre', 'diciembre'],
  fr: ['janvier', 'février', 'mars', 'avril', 'mai', 'juin', 'juillet', 'août', 'septembre', 'octobre', 'novembre', 'décembre'],
  de: ['Januar', 'Februar', 'März', 'April', 'Mai', 'Juni', 'Juli', 'August', 'September', 'Oktober', 'November', 'Dezember'],
};
const __DAYS = {
  pt: ['domingo', 'segunda-feira', 'terça-feira', 'quarta-feira', 'quinta-feira', 'sexta-feira', 'sábado'],
  en: ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'],
  es: ['domingo', 'lunes', 'martes', 'miércoles', 'jueves', 'viernes', 'sábado'],
  fr: ['dimanche', 'lundi', 'mardi', 'mercredi', 'jeudi', 'vendredi', 'samedi'],
  de: ['Sonntag', 'Montag', 'Dienstag', 'Mittwoch', 'Donnerstag', 'Freitag', 'Samstag'],
};
const __names = (tab, l) => tab[__base(l)] || tab.en;
const __tz = () => {
  const off = new Date().getTimezoneOffset();
  if (off === 0) return 'UTC';
  if (off === 180) return 'America/Sao_Paulo';
  const h = Math.round(off / 60);
  return 'Etc/GMT' + (h > 0 ? '+' + h : String(h));
};

function __groupInt(s, grp) {
  let out = '';
  for (let i = 0; i < s.length; i++) { if (i && (s.length - i) % 3 === 0) out += grp; out += s[i]; }
  return out;
}

class NumberFormat {
  constructor(locales, o = {}) {
    this._l = __lang(locales);
    this._o = Object.assign({ style: 'decimal', useGrouping: true, notation: 'standard', signDisplay: 'auto', currencyDisplay: 'symbol' }, o);
    const st = this._o.style;
    const defMax = st === 'currency' ? 2 : st === 'percent' ? 0 : 3;
    const defMin = st === 'currency' ? 2 : 0;
    this._min = o.minimumFractionDigits ?? Math.min(defMin, o.maximumFractionDigits ?? defMin);
    this._max = o.maximumFractionDigits ?? Math.max(defMax, this._min);
    if (o.maximumSignificantDigits) this._sig = o.maximumSignificantDigits;
  }
  formatToParts(n) {
    const parts = [];
    let v = Number(n);
    const o = this._o, sep = __sep(this._l);
    if (!isFinite(v)) return [{ type: isNaN(v) ? 'nan' : 'infinity', value: isNaN(v) ? 'NaN' : '∞' }];
    if (o.style === 'percent') v *= 100;
    let suffix = '';
    if (o.notation === 'compact') {
      const pt = __commaDecimal(this._l);
      const units = pt ? [[1e12, ' tri'], [1e9, ' bi'], [1e6, ' mi'], [1e3, ' mil']] : [[1e12, 'T'], [1e9, 'B'], [1e6, 'M'], [1e3, 'K']];
      for (const [d, s] of units) if (Math.abs(v) >= d) { v /= d; suffix = s; break; }
      if (suffix) { this._max = Math.abs(v) < 10 ? 1 : 0; }
    }
    const neg = v < 0 || Object.is(v, -0) && o.signDisplay === 'negative';
    v = Math.abs(v);
    let txt = this._sig ? Number(v.toPrecision(this._sig)).toString() : v.toFixed(this._max);
    if (!this._sig && txt.includes('.')) {
      let [i, f] = txt.split('.');
      while (f.length > this._min && f.endsWith('0')) f = f.slice(0, -1);
      txt = f.length ? i + '.' + f : i;
    } else if (!this._sig && this._min > 0) txt = txt + '.' + '0'.repeat(this._min);
    let [ip, fp] = txt.split('.');
    if (fp !== undefined && fp.length < this._min) fp = fp.padEnd(this._min, '0');
    if (neg && (v !== 0 || o.signDisplay === 'negative')) parts.push({ type: 'minusSign', value: '-' });
    else if (o.signDisplay === 'always' || (o.signDisplay === 'exceptZero' && v !== 0)) parts.push({ type: 'plusSign', value: '+' });
    let cur = '';
    if (o.style === 'currency') {
      const code = String(o.currency || 'USD').toUpperCase();
      cur = o.currencyDisplay === 'code' ? code : o.currencyDisplay === 'name' ? code : (code === 'USD' && __base(this._l) === 'pt' ? 'US$' : (__CUR[code] || code));
    }
    const curFirst = cur && !(['de', 'fr', 'es', 'it', 'nl', 'pl', 'ru', 'sv', 'fi', 'cs'].includes(__base(this._l)));
    if (cur && curFirst) { parts.push({ type: 'currency', value: cur }); parts.push({ type: 'literal', value: ' ' }); }
    const grouped = o.useGrouping !== false && !(o.useGrouping === 'min2' && ip.length < 5) ? __groupInt(ip, sep.grp) : ip;
    grouped.split(sep.grp).forEach((g, i, a) => { parts.push({ type: 'integer', value: g }); if (i < a.length - 1) parts.push({ type: 'group', value: sep.grp }); });
    if (fp) { parts.push({ type: 'decimal', value: sep.dec }); parts.push({ type: 'fraction', value: fp }); }
    if (suffix) parts.push({ type: 'compact', value: suffix.trim() ? suffix : suffix });
    if (o.style === 'percent') { if (__commaDecimal(this._l) && __base(this._l) !== 'pt') parts.push({ type: 'literal', value: ' ' }); parts.push({ type: 'percentSign', value: '%' }); }
    if (o.style === 'unit' && o.unit) parts.push({ type: 'unit', value: ' ' + o.unit });
    if (cur && !curFirst) { parts.push({ type: 'literal', value: ' ' }); parts.push({ type: 'currency', value: cur }); }
    return parts;
  }
  format(n) { return this.formatToParts(n).map(p => p.value).join(''); }
  formatRange(a, b) { return this.format(a) + '–' + this.format(b); }
  resolvedOptions() { return Object.assign({ locale: this._l, numberingSystem: 'latn', minimumFractionDigits: this._min, maximumFractionDigits: this._max }, this._o); }
  static supportedLocalesOf(l) { return [].concat(l || []); }
}

const __pad = (n, w = 2) => String(n).padStart(w, '0');
class DateTimeFormat {
  constructor(locales, o = {}) {
    this._l = __lang(locales);
    this._o = Object.assign({}, o);
    const has = ['weekday', 'era', 'year', 'month', 'day', 'hour', 'minute', 'second', 'dateStyle', 'timeStyle', 'fractionalSecondDigits', 'dayPeriod', 'timeZoneName'].some(k => k in o);
    if (!has) Object.assign(this._o, { year: 'numeric', month: 'numeric', day: 'numeric' });
    if (o.dateStyle) Object.assign(this._o, o.dateStyle === 'short' ? { day: '2-digit', month: '2-digit', year: 'numeric' }
      : o.dateStyle === 'medium' ? { day: 'numeric', month: 'short', year: 'numeric' } : { day: 'numeric', month: 'long', year: 'numeric', weekday: o.dateStyle === 'full' ? 'long' : undefined });
    if (o.timeStyle) Object.assign(this._o, { hour: '2-digit', minute: '2-digit', second: o.timeStyle === 'short' ? undefined : '2-digit' });
  }
  _get(d) {
    const utc = this._o.timeZone && /^(utc|gmt|etc\/utc)$/i.test(this._o.timeZone);
    return utc ? { y: d.getUTCFullYear(), m: d.getUTCMonth(), d: d.getUTCDate(), w: d.getUTCDay(), h: d.getUTCHours(), mi: d.getUTCMinutes(), s: d.getUTCSeconds() }
               : { y: d.getFullYear(), m: d.getMonth(), d: d.getDate(), w: d.getDay(), h: d.getHours(), mi: d.getMinutes(), s: d.getSeconds() };
  }
  formatToParts(date = new Date()) {
    const d = date instanceof Date ? date : new Date(date);
    if (isNaN(d)) throw new RangeError('Invalid time value');
    const o = this._o, t = this._get(d), b = __base(this._l), en = b === 'en';
    const P = [];
    const lit = v => P.push({ type: 'literal', value: v });
    const months = __names(__MONTHS, this._l), days = __names(__DAYS, this._l);
    if (o.weekday) { const w = days[t.w]; P.push({ type: 'weekday', value: o.weekday === 'long' ? w : w.slice(0, 3) }); lit(', '); }
    const dayV = o.day ? (o.day === '2-digit' ? __pad(t.d) : String(t.d)) : null;
    const yearV = o.year ? (o.year === '2-digit' ? __pad(t.y % 100) : String(t.y)) : null;
    let monV = null, textMonth = false;
    if (o.month) {
      if (o.month === 'long' || o.month === 'short' || o.month === 'narrow') {
        textMonth = true;
        const m = months[t.m];
        monV = o.month === 'long' ? m : o.month === 'narrow' ? m[0] : (b === 'pt' || b === 'es' || b === 'fr' ? m.slice(0, 3) + '.' : m.slice(0, 3));
      } else monV = o.month === '2-digit' ? __pad(t.m + 1) : String(t.m + 1);
    }
    const iso = b === 'sv' || b === 'ja' || b === 'zh' || b === 'ko';
    if (textMonth) {
      if (en) { if (monV) P.push({ type: 'month', value: monV }); if (dayV) { lit(' '); P.push({ type: 'day', value: dayV }); } if (yearV) { lit(dayV ? ', ' : ' '); P.push({ type: 'year', value: yearV }); } }
      else { const de = b === 'pt' || b === 'es' ? ' de ' : ' '; if (dayV) { P.push({ type: 'day', value: dayV + (b === 'de' ? '.' : '') }); lit(de); } if (monV) P.push({ type: 'month', value: monV }); if (yearV) { lit(de); P.push({ type: 'year', value: yearV }); } }
    } else if (dayV || monV || yearV) {
      const sepC = b === 'de' || b === 'ru' || b === 'pl' ? '.' : iso ? '-' : '/';
      const order = iso ? [['year', yearV], ['month', monV], ['day', dayV]] : (en && this._l.toLowerCase() !== 'en-gb') ? [['month', monV], ['day', dayV], ['year', yearV]] : [['day', dayV], ['month', monV], ['year', yearV]];
      const fl = order.filter(x => x[1] !== null);
      fl.forEach(([k, v], i) => { P.push({ type: k, value: v }); if (i < fl.length - 1) lit(sepC); });
    }
    if (o.hour || o.minute || o.second) {
      if (P.length) lit(en ? ', ' : ' ');
      const h12 = o.hour12 ?? (o.hourCycle ? o.hourCycle.startsWith('h1') : en && this._l.toLowerCase() !== 'en-gb');
      let h = t.h;
      if (h12) h = h % 12 || 12;
      if (o.hour) P.push({ type: 'hour', value: o.hour === '2-digit' || !h12 ? __pad(h) : String(h) });
      if (o.minute) { if (o.hour) lit(':'); P.push({ type: 'minute', value: __pad(t.mi) }); }
      if (o.second) { lit(':'); P.push({ type: 'second', value: __pad(t.s) }); }
      if (h12 && o.hour) { lit(' '); P.push({ type: 'dayPeriod', value: t.h < 12 ? 'AM' : 'PM' }); }
    }
    return P;
  }
  format(d) { return this.formatToParts(d).map(p => p.value).join(''); }
  formatRange(a, b) { return this.format(a) + ' – ' + this.format(b); }
  resolvedOptions() { return Object.assign({ locale: this._l, calendar: 'gregory', numberingSystem: 'latn', timeZone: this._o.timeZone || __tz() }, this._o); }
  static supportedLocalesOf(l) { return [].concat(l || []); }
}

class PluralRules {
  constructor(locales, o = {}) { this._l = __lang(locales); this._o = Object.assign({ type: 'cardinal' }, o); }
  select(n) {
    n = Math.abs(Number(n));
    const b = __base(this._l);
    if (this._o.type === 'ordinal') {
      if (b !== 'en') return 'other';
      const m10 = n % 10, m100 = n % 100;
      return m10 === 1 && m100 !== 11 ? 'one' : m10 === 2 && m100 !== 12 ? 'two' : m10 === 3 && m100 !== 13 ? 'few' : 'other';
    }
    if (b === 'pt' || b === 'fr') return Math.floor(n) <= 1 ? 'one' : 'other';
    if (b === 'ja' || b === 'zh' || b === 'ko') return 'other';
    if (b === 'ru' || b === 'uk' || b === 'pl') { const m10 = n % 10, m100 = n % 100; if (m10 === 1 && m100 !== 11) return 'one'; if (m10 >= 2 && m10 <= 4 && (m100 < 12 || m100 > 14)) return 'few'; return 'many'; }
    return n === 1 ? 'one' : 'other';
  }
  resolvedOptions() { return Object.assign({ locale: this._l, pluralCategories: ['one', 'other'] }, this._o); }
  static supportedLocalesOf(l) { return [].concat(l || []); }
}

const __RT = {
  pt: { second: ['segundo', 'segundos'], minute: ['minuto', 'minutos'], hour: ['hora', 'horas'], day: ['dia', 'dias'], week: ['semana', 'semanas'], month: ['mês', 'meses'], quarter: ['trimestre', 'trimestres'], year: ['ano', 'anos'], past: 'há {0}', future: 'em {0}', yesterday: 'ontem', tomorrow: 'amanhã', now: 'agora' },
  es: { second: ['segundo', 'segundos'], minute: ['minuto', 'minutos'], hour: ['hora', 'horas'], day: ['día', 'días'], week: ['semana', 'semanas'], month: ['mes', 'meses'], quarter: ['trimestre', 'trimestres'], year: ['año', 'años'], past: 'hace {0}', future: 'dentro de {0}', yesterday: 'ayer', tomorrow: 'mañana', now: 'ahora' },
  en: { second: ['second', 'seconds'], minute: ['minute', 'minutes'], hour: ['hour', 'hours'], day: ['day', 'days'], week: ['week', 'weeks'], month: ['month', 'months'], quarter: ['quarter', 'quarters'], year: ['year', 'years'], past: '{0} ago', future: 'in {0}', yesterday: 'yesterday', tomorrow: 'tomorrow', now: 'now' },
};
class RelativeTimeFormat {
  constructor(locales, o = {}) { this._l = __lang(locales); this._o = Object.assign({ numeric: 'always', style: 'long' }, o); }
  format(v, unit) {
    v = Number(v); unit = String(unit).replace(/s$/, '');
    const T = __RT[__base(this._l)] || __RT.en;
    if (this._o.numeric === 'auto') { if (unit === 'day' && v === -1) return T.yesterday; if (unit === 'day' && v === 1) return T.tomorrow; if (v === 0 && unit === 'second') return T.now; }
    const a = Math.abs(v), w = (T[unit] || [unit, unit + 's'])[a === 1 ? 0 : 1];
    const num = new NumberFormat(this._l).format(a) + ' ' + w;
    return (v < 0 || Object.is(v, -0) ? T.past : T.future).replace('{0}', num);
  }
  formatToParts(v, u) { return [{ type: 'literal', value: this.format(v, u) }]; }
  resolvedOptions() { return Object.assign({ locale: this._l, numberingSystem: 'latn' }, this._o); }
  static supportedLocalesOf(l) { return [].concat(l || []); }
}

const __fold = s => String(s).normalize('NFD').replace(/[̀-ͯ]/g, '');
class Collator {
  constructor(locales, o = {}) { this._l = __lang(locales); this._o = Object.assign({ sensitivity: 'variant', numeric: false }, o); }
  get compare() {
    const o = this._o;
    return (a, b) => {
      let x = String(a), y = String(b);
      if (o.sensitivity === 'base' || o.sensitivity === 'accent') { x = x.toLowerCase(); y = y.toLowerCase(); }
      if (o.sensitivity === 'base') { x = __fold(x); y = __fold(y); }
      if (o.numeric) {
        const re = /(\d+)|(\D+)/g; const xa = x.match(re) || [], ya = y.match(re) || [];
        for (let i = 0; i < Math.min(xa.length, ya.length); i++) {
          const p = xa[i], q = ya[i];
          if (/^\d/.test(p) && /^\d/.test(q)) { const d = Number(p) - Number(q); if (d) return d < 0 ? -1 : 1; }
          else { const c = __cmp(p, q); if (c) return c; }
        }
        return xa.length - ya.length < 0 ? -1 : xa.length > ya.length ? 1 : 0;
      }
      return __cmp(x, y);
    };
  }
  resolvedOptions() { return Object.assign({ locale: this._l, usage: 'sort', ignorePunctuation: false }, this._o); }
  static supportedLocalesOf(l) { return [].concat(l || []); }
}
/* ordem "humana": sem acento primeiro, minuscula antes de maiuscula, depois o codigo */
function __cmp(a, b) {
  const fa = __fold(a).toLowerCase(), fb = __fold(b).toLowerCase();
  if (fa < fb) return -1; if (fa > fb) return 1;
  if (a === b) return 0;
  const la = a.toLowerCase(), lb = b.toLowerCase();
  if (la !== lb) return la < lb ? -1 : 1;
  return a > b ? -1 : 1;
}

class ListFormat {
  constructor(locales, o = {}) { this._l = __lang(locales); this._o = Object.assign({ type: 'conjunction', style: 'long' }, o); }
  format(list) {
    const a = [...list].map(String); if (a.length < 2) return a.join('');
    const b = __base(this._l), or = this._o.type === 'disjunction';
    const word = or ? ({ pt: 'ou', es: 'o', fr: 'ou', de: 'oder' }[b] || 'or') : ({ pt: 'e', es: 'y', fr: 'et', de: 'und', it: 'e' }[b] || 'and');
    const comma = b === 'en' && a.length > 2 ? ',' : '';
    return a.slice(0, -1).join(', ') + comma + ' ' + word + ' ' + a[a.length - 1];
  }
  formatToParts(l) { return [{ type: 'literal', value: this.format(l) }]; }
}

class Segmenter {
  constructor(locales, o = {}) { this._l = __lang(locales); this._g = o.granularity || 'grapheme'; }
  segment(input) {
    const s = String(input), g = this._g, out = [];
    if (g === 'word') { const re = /[\p{L}\p{N}_'’-]+|\s+|[^\p{L}\p{N}\s]/gu; let m; while ((m = re.exec(s))) out.push({ segment: m[0], index: m.index, input: s, isWordLike: /[\p{L}\p{N}]/u.test(m[0]) }); }
    else if (g === 'sentence') { const re = /[^.!?]+[.!?]*\s*/g; let m; while ((m = re.exec(s))) out.push({ segment: m[0], index: m.index, input: s }); }
    else { const re = /\P{M}\p{M}*|\p{M}+/gu; let m; while ((m = re.exec(s))) out.push({ segment: m[0], index: m.index, input: s }); }
    const res = { [Symbol.iterator]() { return out[Symbol.iterator](); }, containing(i) { return out.find(x => i >= x.index && i < x.index + x.segment.length); } };
    return res;
  }
}
class DisplayNames {
  constructor(locales, o = {}) { this._o = o; }
  of(code) { const t = { BR: 'Brasil', US: 'Estados Unidos', PT: 'Portugal', pt: 'português', en: 'inglês', es: 'espanhol' }; return t[code] || code; }
}

G.Intl = {
  NumberFormat, DateTimeFormat, PluralRules, RelativeTimeFormat, Collator, ListFormat, Segmenter, DisplayNames,
  Locale: class Locale { constructor(t) { this.baseName = String(t); this.language = String(t).split('-')[0]; this.region = String(t).split('-')[1]; } toString() { return this.baseName; } maximize() { return this; } },
  getCanonicalLocales(l) { return [].concat(l || []).map(String); },
  supportedValuesOf() { return []; },
  DurationFormat: class DurationFormat { format(d) { return Object.entries(d).map(([k, v]) => v + ' ' + k).join(', '); } },
};
const __numToLocale = Number.prototype.toLocaleString;
Number.prototype.toLocaleString = function (l, o) { try { return new NumberFormat(l, o).format(this); } catch (e) { return __numToLocale.call(this); } };
if (typeof BigInt === 'function') BigInt.prototype.toLocaleString = function (l, o) { return new NumberFormat(l, o).format(Number(this)); };
Date.prototype.toLocaleDateString = function (l, o = {}) { const has = ['year', 'month', 'day', 'weekday', 'dateStyle'].some(k => k in o); return new DateTimeFormat(l, has ? o : Object.assign({ year: 'numeric', month: 'numeric', day: 'numeric' }, o)).format(this); };
Date.prototype.toLocaleTimeString = function (l, o = {}) { const has = ['hour', 'minute', 'second', 'timeStyle'].some(k => k in o); return new DateTimeFormat(l, has ? o : Object.assign({ hour: 'numeric', minute: '2-digit', second: '2-digit' }, o)).format(this); };
Date.prototype.toLocaleString = function (l, o = {}) { const has = Object.keys(o).some(k => k !== 'timeZone' && k !== 'hour12'); return new DateTimeFormat(l, has ? o : Object.assign({ year: 'numeric', month: 'numeric', day: 'numeric', hour: 'numeric', minute: '2-digit', second: '2-digit' }, o)).format(this); };
String.prototype.localeCompare = function (b, l, o) { return new Collator(l, o).compare(String(this), String(b)); };
Array.prototype.toLocaleString = function (l, o) { return this.map(x => x == null ? '' : x.toLocaleString(l, o)).join(','); };

/* ------------------------------------------------ CSSStyleSheet construivel */
function __splitRules(t) {
  const out = []; let depth = 0, cur = '', q = '';
  for (let i = 0; i < t.length; i++) {
    const c = t[i];
    if (q) { cur += c; if (c === q && t[i - 1] !== '\\') q = ''; continue; }
    if (c === '"' || c === "'") { q = c; cur += c; continue; }
    if (c === '/' && t[i + 1] === '*') { const e = t.indexOf('*/', i + 2); i = e < 0 ? t.length : e + 1; continue; }
    cur += c;
    if (c === '{') depth++;
    else if (c === '}') { depth--; if (depth <= 0) { depth = 0; if (cur.trim()) out.push(cur.trim()); cur = ''; } }
    else if (c === ';' && depth === 0) { if (cur.trim()) out.push(cur.trim()); cur = ''; }
  }
  if (cur.trim()) out.push(cur.trim());
  return out;
}
class CSSRule {
  constructor(text, sheet) {
    this.cssText = text; this.parentStyleSheet = sheet;
    const b = text.indexOf('{');
    this.selectorText = b > 0 ? text.slice(0, b).trim() : '';
    this.type = text.startsWith('@media') ? 4 : text.startsWith('@') ? 0 : 1;
  }
}
class CSSStyleSheet {
  constructor(o = {}) { this._rules = []; this._hosts = new Set(); this.disabled = !!o.disabled; this.media = o.media || ''; this.ownerNode = null; this.href = null; }
  get cssRules() { return this._rules; }
  get rules() { return this._rules; }
  replaceSync(text) { this._rules = __splitRules(String(text)).map(r => new CSSRule(r, this)); this._refresh(); }
  replace(text) { try { this.replaceSync(text); return Promise.resolve(this); } catch (e) { return Promise.reject(e); } }
  insertRule(r, i = 0) { this._rules.splice(i, 0, new CSSRule(String(r), this)); this._refresh(); return i; }
  deleteRule(i) { this._rules.splice(i, 1); this._refresh(); }
  addRule(s, b, i) { return this.insertRule(s + '{' + b + '}', i ?? this._rules.length); }
  removeRule(i) { this.deleteRule(i || 0); }
  _text() { return this.disabled ? '' : this._rules.map(r => r.cssText).join('\n'); }
  _refresh() { for (const h of this._hosts) __adoptRender(h); }
}
/* adotadas viram um <style> no documento (ou dentro do host do shadow root) */
function __adoptRender(host) {
  const sheets = host.__adopted || [];
  let el = host.__adoptEl;
  const container = host === document ? (document.head || document.documentElement) : host;
  if (!el || !el.parentNode) {
    el = document.createElement('style'); el.setAttribute('data-vela-adopted', '');
    host.__adoptEl = el;
    if (container) container.insertBefore(el, container.firstChild);
  }
  el.textContent = sheets.map(s => s._text()).join('\n');
}
function __adoptProp(proto) {
  Object.defineProperty(proto, 'adoptedStyleSheets', {
    configurable: true,
    get() { return this.__adopted || (this.__adopted = []); },
    set(v) {
      const list = Array.from(v || []);
      for (const s of this.__adopted || []) if (s._hosts) s._hosts.delete(this);
      for (const s of list) if (s && s._hosts) s._hosts.add(this);
      this.__adopted = list;
      __adoptRender(this);
    },
  });
}
__adoptProp(Document.prototype);
__adoptProp(Element.prototype);
if (typeof ShadowRoot === 'function') __adoptProp(ShadowRoot.prototype);
G.CSSStyleSheet = CSSStyleSheet; G.CSSRule = CSSRule; G.CSSStyleRule = CSSRule; G.CSSMediaRule = CSSRule;
G.StyleSheet = CSSStyleSheet;

/* ---------------------------------------------------------- CSS.supports */
CSS.supports = function (prop, value) {
  const cond = arguments.length >= 2 ? '(' + String(prop) + ': ' + String(value) + ')' : String(prop);
  return !!V.cssSupports(cond.trim().startsWith('(') || /^(not|selector)/i.test(cond.trim()) ? cond : '(' + cond + ')');
};
CSS.registerProperty = function () {};
CSS.highlights = new Map();
if (!CSS.px) for (const u of ['px', 'em', 'rem', 'vw', 'vh', 'percent', 's', 'ms', 'deg', 'number']) CSS[u] = v => ({ value: v, unit: u, toString() { return v + (u === 'percent' ? '%' : u === 'number' ? '' : u); } });

/* --------------------------------------------- MessageChannel / Broadcast */
class MessagePort extends EventTarget {
  constructor() { super(); this._other = null; this._closed = false; this.onmessage = null; }
  postMessage(data) {
    const o = this._other; if (!o || this._closed) return;
    let d; try { d = structuredClone(data); } catch (e) { d = data; }
    setTimeout(() => { if (!o._closed) o.dispatchEvent(new MessageEvent('message', { data: d })); }, 0);
  }
  start() {} close() { this._closed = true; }
}
class MessageChannel { constructor() { this.port1 = new MessagePort(); this.port2 = new MessagePort(); this.port1._other = this.port2; this.port2._other = this.port1; } }
const __bc = new Map();
class BroadcastChannel extends EventTarget {
  constructor(name) { super(); this.name = String(name); if (!__bc.has(this.name)) __bc.set(this.name, new Set()); __bc.get(this.name).add(this); this.onmessage = null; }
  postMessage(data) { for (const c of __bc.get(this.name) || []) if (c !== this) setTimeout(() => c.dispatchEvent(new MessageEvent('message', { data })), 0); }
  close() { const s = __bc.get(this.name); if (s) s.delete(this); }
}
G.MessageChannel = MessageChannel; G.MessagePort = MessagePort; G.BroadcastChannel = BroadcastChannel;

/* ------------------------------------------------- blob: e data: URLs */
const __blobs = new Map(); let __blobN = 0;
URL.createObjectURL = function (b) { const u = 'blob:' + location.origin + '/' + (++__blobN); __blobs.set(u, b); return u; };
URL.revokeObjectURL = function (u) { __blobs.delete(String(u)); };
function __dataText(u) {
  const m = /^data:([^,]*?),(.*)$/s.exec(u); if (!m) return null;
  const b64 = /;base64$/i.test(m[1]);
  try { return b64 ? decodeURIComponent(escape(atob(m[2]))) : decodeURIComponent(m[2]); } catch (e) { return b64 ? atob(m[2]) : m[2]; }
}
G.__vela_url_text = function (u) {           /* blob:/data: -> texto (Worker, fetch) */
  u = String(u);
  if (u.startsWith('blob:')) { const b = __blobs.get(u); return b ? b._t : null; }
  if (u.startsWith('data:')) return __dataText(u);
  return null;
};
const __origFetch = G.fetch;
G.fetch = function (input, init) {
  const u = typeof input === 'string' ? input : input && input.url;
  if (u && (u.startsWith('blob:') || u.startsWith('data:'))) {
    const t = G.__vela_url_text(u);
    if (t === null) return Promise.reject(new TypeError('Failed to fetch'));
    const type = u.startsWith('blob:') ? (__blobs.get(u).type || 'text/plain') : (/^data:([^;,]*)/.exec(u)[1] || 'text/plain');
    return Promise.resolve(new Response(t, { status: 200, headers: { 'content-type': type } }));
  }
  return __origFetch.apply(this, arguments);
};

/* ------------------------------------------------- Worker (mesma thread)
 * O script roda isolado num escopo proprio (self/postMessage/onmessage) e as
 * mensagens sao assincronas, como num worker de verdade; so nao ha uma
 * segunda thread (calculo pesado num worker ocupa a pagina). */
class Worker extends EventTarget {
  constructor(url, opts = {}) {
    super();
    this.onmessage = null; this.onerror = null; this._dead = false;
    const href = String(url).startsWith('blob:') || String(url).startsWith('data:') ? String(url) : new URL(String(url), location.href).href;
    const inner = new EventTarget();
    const worker = this;
    const scope = {
      self: null, onmessage: null, onerror: null, location: new URL(href.startsWith('blob:') || href.startsWith('data:') ? location.href : href),
      navigator, console, setTimeout, clearTimeout, setInterval, clearInterval, queueMicrotask, fetch: G.fetch, performance, crypto,
      TextEncoder, TextDecoder, URL, URLSearchParams, Blob, Response, Request, Headers, AbortController, structuredClone, atob, btoa,
      postMessage(d) { let c; try { c = structuredClone(d); } catch (e) { c = d; } setTimeout(() => { if (!worker._dead) worker.dispatchEvent(new MessageEvent('message', { data: c })); }, 0); },
      addEventListener: (t, f, o) => inner.addEventListener(t, f, o),
      removeEventListener: (t, f, o) => inner.removeEventListener(t, f, o),
      close() { worker._dead = true; },
      importScripts(...us) { for (const u of us) { const t = __workerSource(new URL(u, href.startsWith('http') ? href : location.href).href); if (t !== null) run(t); } },
    };
    scope.self = scope; scope.globalThis = scope;
    inner._scope = scope;
    const run = code => { try { new Function('__s', 'with (__s) {\n' + code + '\n}')(scope); } catch (e) { setTimeout(() => this.dispatchEvent(new ErrorEvent('error', { message: String(e && e.message || e), error: e })), 0); } };
    this._deliver = data => {
      const ev = new MessageEvent('message', { data });
      if (typeof scope.onmessage === 'function') { try { scope.onmessage.call(scope, ev); } catch (e) { reportError(e); } }
      inner.dispatchEvent(ev);
    };
    setTimeout(() => {
      if (opts.type === 'module') { this.dispatchEvent(new ErrorEvent('error', { message: 'module workers: ainda nao suportados' })); return; }
      const src = __workerSource(href);
      if (src === null) { this.dispatchEvent(new ErrorEvent('error', { message: 'nao foi possivel carregar o worker ' + href })); return; }
      run(src);
      for (const d of this._queue) this._deliver(d);
      this._queue = null;
    }, 0);
    this._queue = [];
  }
  postMessage(d) {
    if (this._dead) return;
    let c; try { c = structuredClone(d); } catch (e) { c = d; }
    if (this._queue) this._queue.push(c); else setTimeout(() => !this._dead && this._deliver(c), 0);
  }
  terminate() { this._dead = true; }
}
function __workerSource(href) {
  const t = G.__vela_url_text(href);
  if (t !== null) return t;
  try { const r = V.fetch(href, 'GET', null, null); return r && r.status === 200 ? String(r.body) : null; } catch (e) { return null; }
}
G.Worker = Worker;
G.SharedWorker = class SharedWorker extends EventTarget { constructor(u) { super(); const w = new Worker(u); this.port = new MessagePort(); const p2 = new MessagePort(); this.port._other = p2; p2._other = this.port; } };

/* FileReader: o despacho do evento ja chama onload (antes era chamado duas vezes) */
FileReader.prototype.readAsText = function (b) { setTimeout(() => { this.result = b._t; this.readyState = 2; this.dispatchEvent(new ProgressEvent('load')); this.dispatchEvent(new ProgressEvent('loadend')); }, 0); };
FileReader.prototype.readAsDataURL = function (b) { setTimeout(() => { this.result = 'data:' + (b.type || 'application/octet-stream') + ';base64,' + btoa(unescape(encodeURIComponent(b._t))); this.readyState = 2; this.dispatchEvent(new ProgressEvent('load')); this.dispatchEvent(new ProgressEvent('loadend')); }, 0); };
FileReader.prototype.readAsArrayBuffer = function (b) { setTimeout(() => { this.result = new TextEncoder().encode(b._t).buffer; this.readyState = 2; this.dispatchEvent(new ProgressEvent('load')); this.dispatchEvent(new ProgressEvent('loadend')); }, 0); };

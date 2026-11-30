// 通用字幕转换模块（WebVTT / Netflix DFXP / IMSC1.1 / Amazon TTMLv2 -> 标准 UTF-8 SRT）
// 默认完整保留日文 Ruby 括号注音 漢字(かんじ)、斜体 <i>、加粗 <b> 与顶部位置 {\an8}

export function decodeHtmlEntities(str) {
  return String(str || '')
    .replace(/&lrm;|&rlm;|\u200e|\u200f|\u202a|\u202b|\u202c|\u202d|\u202e/gi, '')
    .replace(/&#(\d+);/g, (_, dec) => String.fromCharCode(parseInt(dec, 10)))
    .replace(/&#x([0-9a-fA-F]+);/g, (_, hex) => String.fromCharCode(parseInt(hex, 16)))
    .replace(/&nbsp;/gi, ' ')
    .replace(/&quot;/gi, '"')
    .replace(/&apos;|&#39;/gi, "'")
    .replace(/&lt;/gi, '<')
    .replace(/&gt;/gi, '>')
    .replace(/&amp;/gi, '&');
}

export function secondsToSrtTimestamp(totalSeconds) {
  const clamped = Math.max(0, Number(totalSeconds) || 0);
  const totalMs = Math.round(clamped * 1000);
  const ms = totalMs % 1000;
  const totalSec = Math.floor(totalMs / 1000);
  const s = totalSec % 60;
  const totalMin = Math.floor(totalSec / 60);
  const m = totalMin % 60;
  const h = Math.floor(totalMin / 60);
  return (
    String(h).padStart(2, '0') +
    ':' +
    String(m).padStart(2, '0') +
    ':' +
    String(s).padStart(2, '0') +
    ',' +
    String(ms).padStart(3, '0')
  );
}

function parseVttTimeToSeconds(rawTime) {
  const clean = String(rawTime || '').trim().replace(',', '.');
  const parts = clean.split(':');
  if (parts.length === 3) {
    return parseInt(parts[0], 10) * 3600 + parseInt(parts[1], 10) * 60 + parseFloat(parts[2]);
  }
  if (parts.length === 2) {
    return parseInt(parts[0], 10) * 60 + parseFloat(parts[1]);
  }
  return parseFloat(clean) || 0;
}

function parseTtmlTime(rawVal, tickRate, frameRate) {
  if (!rawVal) return 0;
  const val = String(rawVal).trim();
  let m = val.match(/^(\d+(?:\.\d+)?)t$/i);
  if (m) return parseFloat(m[1]) / (tickRate || 10000000);
  m = val.match(/^(\d+(?:\.\d+)?)ms$/i);
  if (m) return parseFloat(m[1]) / 1000;
  m = val.match(/^(\d+(?:\.\d+)?)s$/i);
  if (m) return parseFloat(m[1]);
  m = val.match(/^(\d{1,2}):(\d{2}):(\d{2})(?:[.,](\d{1,3})|:(\d{1,2}))?$/);
  if (m) {
    const h = parseInt(m[1], 10);
    const min = parseInt(m[2], 10);
    const sec = parseInt(m[3], 10);
    let frac = 0;
    if (m[4] !== undefined) frac = parseInt(m[4].padEnd(3, '0'), 10) / 1000;
    else if (m[5] !== undefined) frac = parseInt(m[5], 10) / (frameRate || 24);
    return h * 3600 + min * 60 + sec + frac;
  }
  return 0;
}

function cleanCueTextForSrt(rawCueText, { keepRuby = true } = {}) {
  let s = String(rawCueText || '');
  s = s.replace(/<rp>[\s\S]*?<\/rp>/gi, '');
  if (keepRuby) {
    s = s.replace(/<rt[^>]*>([\s\S]*?)<\/rt>/gi, '($1)');
  } else {
    s = s.replace(/<rt[^>]*>[\s\S]*?<\/rt>/gi, '');
  }
  s = s.replace(/<\/?ruby[^>]*>/gi, '');
  s = s.replace(/<\/?c(?:\.[^>\s]*)?[^>]*>/gi, '');
  s = s.replace(/<\/?v[^>]*>/gi, '');
  s = s.replace(/<\/?lang[^>]*>/gi, '');
  s = s.replace(/<\d{1,2}:\d{2}(?::\d{2})?[.,]\d{1,3}>/g, '');
  s = s.replace(/<(?!\/?(?:i|b|u)\b)[^>]+>/gi, '');
  s = decodeHtmlEntities(s);
  return s
    .split(/\r?\n/)
    .map((line) => line.replace(/[ \t]+/g, ' ').trim())
    .filter(Boolean)
    .join('\n')
    .trim();
}

function mergeAndFormatCuesToSrt(cues) {
  if (!cues || !cues.length) return '';
  cues.sort((a, b) => a.start - b.start || a.end - b.end);
  const merged = [];
  for (const cue of cues) {
    if (!cue.text) continue;
    const prev = merged[merged.length - 1];
    if (prev && Math.abs(prev.start - cue.start) < 0.002 && Math.abs(prev.end - cue.end) < 0.002) {
      const existingLines = prev.text.split('\n');
      for (const l of cue.text.split('\n')) {
        if (!existingLines.includes(l)) existingLines.push(l);
      }
      prev.text = existingLines.join('\n');
    } else {
      merged.push({ start: cue.start, end: cue.end, text: cue.text });
    }
  }
  return (
    merged
      .map(
        (c, idx) =>
          `${idx + 1}\n${secondsToSrtTimestamp(c.start)} --> ${secondsToSrtTimestamp(c.end)}\n${c.text}`
      )
      .join('\n\n') + '\n'
  );
}

export function vttToSrt(vttText, options = { keepRuby: true }) {
  const normalized = String(vttText || '')
    .replace(/^\uFEFF/, '')
    .replace(/\r\n/g, '\n')
    .replace(/\r/g, '\n');
  const blocks = normalized.split(/\n{2,}/);
  const cues = [];
  const timeRe = /((?:\d{1,2}:)?\d{2}:\d{2}[.,]\d{1,3})\s*-->\s*((?:\d{1,2}:)?\d{2}:\d{2}[.,]\d{1,3})([^\n]*)/;

  for (const block of blocks) {
    const trimmed = block.trim();
    if (!trimmed || /^(?:WEBVTT|NOTE\b|STYLE\b|REGION\b)/i.test(trimmed)) continue;
    const lines = trimmed.split('\n');
    let timeLineIdx = -1;
    let timeMatch = null;
    for (let i = 0; i < lines.length; i++) {
      const m = lines[i].match(timeRe);
      if (m) {
        timeLineIdx = i;
        timeMatch = m;
        break;
      }
    }
    if (timeLineIdx === -1 || !timeMatch) continue;
    const startSec = parseVttTimeToSeconds(timeMatch[1]);
    const endSec = parseVttTimeToSeconds(timeMatch[2]);
    const settings = timeMatch[3] || '';
    const linePosMatch = settings.match(/\bline:(\d+(?:\.\d+)?)%/i);
    const isTop = linePosMatch && parseFloat(linePosMatch[1]) < 40;
    const rawBody = lines.slice(timeLineIdx + 1).join('\n');
    let text = cleanCueTextForSrt(rawBody, options);
    if (text) {
      if (isTop && !text.startsWith('{\\an8}')) text = `{\\an8}${text}`;
      cues.push({ start: startSec, end: endSec, text });
    }
  }
  return mergeAndFormatCuesToSrt(cues);
}

function parseXmlAttrs(attrStr) {
  const attrs = {};
  const re = /([a-zA-Z0-9_:-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')/g;
  let m;
  while ((m = re.exec(attrStr || '')) !== null) {
    attrs[m[1]] = m[2] !== undefined ? m[2] : m[3];
  }
  return attrs;
}

/**
 * 轻量嵌套 XML 节点解析器（支持嵌套 <span> 与 tts:ruby="text" / italic / bold）
 */
function renderTtmlInline(innerXml, parentStyle, styles, keepRuby) {
  // 递归展开嵌套 span：通过简单标签栈处理，无需外部 DOM 依赖
  const tokenRe = /<(\/?)([a-zA-Z0-9_:-]+)([^>]*?)(\/?)>|([^<]+)/g;
  const stack = [{ style: parentStyle || null, italic: false, bold: false, ruby: false }];
  let out = '';
  let m;

  while ((m = tokenRe.exec(innerXml)) !== null) {
    if (m[5] !== undefined) {
      const top = stack[stack.length - 1];
      // XML 源码中的缩进换行不作为字幕断行（真正换行由 <br/> 显式产生）
      let chunk = m[5].replace(/\r?\n[ \t]*/g, '');
      if (!chunk) continue;
      if (top.ruby) {
        if (!keepRuby) continue;
        chunk = `(${chunk})`;
      }
      if (top.bold) chunk = `<b>${chunk}</b>`;
      if (top.italic) chunk = `<i>${chunk}</i>`;
      out += chunk;
      continue;
    }

    const isClose = m[1] === '/';
    const rawTag = m[2];
    const tag = rawTag.includes(':') ? rawTag.split(':').pop().toLowerCase() : rawTag.toLowerCase();
    const selfClosing = m[4] === '/';

    if (tag === 'br') {
      out += '\n';
      continue;
    }

    if (isClose) {
      if (stack.length > 1) stack.pop();
      continue;
    }

    if (selfClosing) continue;

    const attrs = parseXmlAttrs(m[3]);
    const prev = stack[stack.length - 1];
    const styleId = attrs.style || prev.style;
    const styleDef = styleId ? styles[styleId] : null;
    const italic =
      prev.italic ||
      attrs['tts:fontStyle'] === 'italic' ||
      Boolean(styleDef && styleDef.italic);
    const bold =
      prev.bold ||
      attrs['tts:fontWeight'] === 'bold' ||
      Boolean(styleDef && styleDef.bold);
    const ruby =
      prev.ruby ||
      attrs['tts:ruby'] === 'text' ||
      tag === 'rt' ||
      Boolean(styleDef && styleDef.ruby);

    stack.push({ style: styleId, italic, bold, ruby });
  }

  return out;
}

export function ttmlToSrt(xmlText, options = { keepRuby: true }) {
  const keepRuby = options.keepRuby !== false;
  const raw = String(xmlText || '').replace(/^\uFEFF/, '');
  const tickMatch = raw.match(/tickRate\s*=\s*["'](\d+)["']/i);
  const frameMatch = raw.match(/frameRate\s*=\s*["'](\d+(?:\.\d+)?)["']/i);
  const tickRate = tickMatch ? parseInt(tickMatch[1], 10) : 10000000;
  const frameRate = frameMatch ? parseFloat(frameMatch[1]) : 24;

  const styles = {};
  const styleRe = /<(?:[a-zA-Z0-9_-]+:)?style\b([^>]*?)\/?>/gi;
  let sm;
  while ((sm = styleRe.exec(raw)) !== null) {
    const attrs = parseXmlAttrs(sm[1]);
    const id = attrs['xml:id'] || attrs.id;
    if (!id) continue;
    styles[id] = {
      italic: attrs['tts:fontStyle'] === 'italic',
      bold: attrs['tts:fontWeight'] === 'bold',
      ruby: attrs['tts:ruby'] === 'text',
    };
  }

  const regionsTop = {};
  const regionRe = /<(?:[a-zA-Z0-9_-]+:)?region\b([^>]*?)\/?>/gi;
  let rm;
  while ((rm = regionRe.exec(raw)) !== null) {
    const attrs = parseXmlAttrs(rm[1]);
    const id = attrs['xml:id'] || attrs.id;
    if (!id) continue;
    const origin = attrs['tts:origin'] || '';
    const om = origin.match(/\s(\d+(?:\.\d+)?)%/);
    if (om && parseFloat(om[1]) < 45) {
      regionsTop[id] = true;
    }
  }

  const bodyAttrsMatch = raw.match(/<(?:[a-zA-Z0-9_-]+:)?body\b([^>]*)>/i);
  const bodyStyle = bodyAttrsMatch ? parseXmlAttrs(bodyAttrsMatch[1]).style || null : null;

  const cues = [];
  const pRe = /<(?:[a-zA-Z0-9_-]+:)?p\b([^>]*)>([\s\S]*?)<\/(?:[a-zA-Z0-9_-]+:)?p>/gi;
  let pm;
  while ((pm = pRe.exec(raw)) !== null) {
    const attrs = parseXmlAttrs(pm[1]);
    if (!attrs.begin) continue;
    const startSec = parseTtmlTime(attrs.begin, tickRate, frameRate);
    const endSec = attrs.end
      ? parseTtmlTime(attrs.end, tickRate, frameRate)
      : startSec + (attrs.dur ? parseTtmlTime(attrs.dur, tickRate, frameRate) : 2);

    const pStyle = attrs.style || bodyStyle;
    const pStyleDef = pStyle ? styles[pStyle] : null;
    let rendered = renderTtmlInline(pm[2], pStyle, styles, keepRuby).trim();
    const pItalic = attrs['tts:fontStyle'] === 'italic' || Boolean(pStyleDef && pStyleDef.italic);
    const pBold = attrs['tts:fontWeight'] === 'bold' || Boolean(pStyleDef && pStyleDef.bold);
    if (pBold && rendered && !rendered.includes('<b>')) rendered = `<b>${rendered}</b>`;
    if (pItalic && rendered && !rendered.includes('<i>')) rendered = `<i>${rendered}</i>`;

    // 合并相邻同类标签 `<i>a</i><i>b</i>` -> `<i>ab</i>`
    rendered = rendered.replace(/<\/i><i>/g, '').replace(/<\/b><b>/g, '');

    let text = cleanCueTextForSrt(rendered, { keepRuby });
    if (!text) continue;
    if (attrs.region && regionsTop[attrs.region] && !text.startsWith('{\\an8}')) {
      text = `{\\an8}${text}`;
    }
    cues.push({ start: startSec, end: endSec, text });
  }

  return mergeAndFormatCuesToSrt(cues);
}

export function convertSubtitleToSrt(rawText, srcExt = '', options = { keepRuby: true }) {
  const trimmed = String(rawText || '').trim();
  if (!trimmed) return '';
  const ext = String(srcExt || '').toLowerCase();
  if (ext === 'vtt' || /^WEBVTT\b/i.test(trimmed)) {
    return vttToSrt(trimmed, options);
  }
  if (ext === 'dfxp' || ext === 'xml' || ext === 'ttml2' || ext === 'ttml' || /^<\?xml|<tt\b/i.test(trimmed)) {
    return ttmlToSrt(trimmed, options);
  }
  return vttToSrt(trimmed, options) || trimmed;
}

export function sanitizeFilename(name) {
  return String(name || '')
    .replace(/[\uFEFF\u200B-\u200F\u202A-\u202E]/g, '')
    .replace(/[:*?"<>|\\\/]+/g, '_')
    .replace(/\s+/g, '.')
    .replace(/\.{2,}/g, '.')
    .replace(/^\.+|\.+$/g, '');
}

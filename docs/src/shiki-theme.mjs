const foreground = '#e8e8e8';
const muted = '#989898';
const accent = '#49c0b6';
const green = '#82cb4d';
const orange = '#ff8c00';
const blue = '#02a7ff';
const alert = '#ff5050';
const yellow = '#e0b050';
const purple = '#c8a2ff';

function theme(name, type, bg, fg, tokens) {
  return {
    name,
    type,
    colors: {
      'editor.background': bg,
      'editor.foreground': fg,
    },
    settings: [
      { settings: { foreground: fg, background: bg } },
      ...tokens,
    ],
  };
}

function tokens(c) {
  return [
    { scope: ['comment', 'punctuation.definition.comment'], settings: { foreground: c.muted, fontStyle: 'italic' } },
    { scope: ['keyword', 'storage', 'storage.type', 'storage.modifier', 'keyword.control'], settings: { foreground: c.accent } },
    { scope: ['string', 'string.quoted', 'constant.other.symbol'], settings: { foreground: c.green } },
    { scope: ['constant.numeric', 'constant.language', 'constant.character'], settings: { foreground: c.orange } },
    { scope: ['entity.name.function', 'support.function', 'meta.function-call.generic'], settings: { foreground: c.blue } },
    { scope: ['entity.name.type', 'entity.name.class', 'support.type', 'support.class'], settings: { foreground: c.yellow } },
    { scope: ['variable', 'variable.other', 'meta.definition.variable.name'], settings: { foreground: c.fg } },
    { scope: ['variable.parameter'], settings: { foreground: c.yellow } },
    { scope: ['variable.other.property', 'support.type.property-name', 'entity.name.tag'], settings: { foreground: c.blue } },
    { scope: ['keyword.operator', 'punctuation', 'meta.brace'], settings: { foreground: c.muted } },
    { scope: ['invalid', 'invalid.illegal'], settings: { foreground: c.alert } },
    { scope: ['markup.heading', 'entity.name.section'], settings: { foreground: c.green, fontStyle: 'bold' } },
    { scope: ['markup.bold'], settings: { fontStyle: 'bold' } },
    { scope: ['markup.italic'], settings: { fontStyle: 'italic' } },
    { scope: ['markup.inline.raw', 'markup.raw'], settings: { foreground: c.orange } },
    { scope: ['markup.inserted'], settings: { foreground: c.green } },
    { scope: ['markup.deleted'], settings: { foreground: c.alert } },
    { scope: ['meta.decorator', 'entity.name.function.decorator'], settings: { foreground: c.purple } },
    { scope: ['support.constant', 'constant.other'], settings: { foreground: c.yellow } },
  ];
}

export const servoDark = theme('servo-dark', 'dark', '#26222d', foreground, tokens({ fg: foreground, muted, accent, green, orange, blue, alert, yellow, purple }));

export const servoLight = theme('servo-light', 'light', '#f7f1e1', '#201d26', tokens({
  fg: '#201d26',
  muted: '#6f6a63',
  accent: '#17756c',
  green: '#446c1d',
  orange: '#a84700',
  blue: '#0d5f8f',
  alert: '#b3261e',
  yellow: '#7d5c0a',
  purple: '#6b3fa0',
}));

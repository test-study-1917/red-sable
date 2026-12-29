import createDOMPurify from 'dompurify';
import mammoth from 'mammoth';

const sanitizer = createDOMPurify(window);
sanitizer.addHook('uponSanitizeAttribute', (_node, attribute) => {
  if (attribute.attrName === 'src') {
    attribute.keepAttr = /^data:image\/(?:png|jpeg|gif|webp|bmp|avif|svg\+xml);base64,/i.test(
      attribute.attrValue
    );
  }
  if (attribute.attrName === 'href') {
    const url = URL.parse(attribute.attrValue);
    attribute.keepAttr = url?.protocol === 'https:' || url?.protocol === 'http:';
  }
});
sanitizer.addHook('afterSanitizeAttributes', (node) => {
  if (node instanceof HTMLAnchorElement && node.hasAttribute('href')) {
    node.target = '_blank';
    node.rel = 'noopener noreferrer';
  }
});

export async function renderDocx(arrayBuffer: ArrayBuffer): Promise<string> {
  const preview = await mammoth.convertToHtml(
    { arrayBuffer },
    { externalFileAccess: false, includeEmbeddedStyleMap: false }
  );
  return sanitizer.sanitize(preview.value, {
    ALLOWED_TAGS: [
      'p',
      'h1',
      'h2',
      'h3',
      'h4',
      'h5',
      'h6',
      'strong',
      'em',
      'u',
      's',
      'sup',
      'sub',
      'br',
      'a',
      'ul',
      'ol',
      'li',
      'table',
      'thead',
      'tbody',
      'th',
      'tr',
      'td',
      'img',
    ],
    ALLOWED_ATTR: ['alt', 'colspan', 'href', 'rowspan', 'src'],
    ALLOW_ARIA_ATTR: false,
    ALLOW_DATA_ATTR: false,
  });
}

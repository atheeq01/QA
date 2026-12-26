// Only the sanitized instruction may enter chat history or a provider request.
export type TestLogin = [string, string];
export function splitTestLogin(input: string): { prompt: string; login?: TestLogin; invalid?: boolean } {
  const prompt = input.trim();
  const pair = /^(?:please\s+)?(?:use\s+)?(?:the\s+)?user\s*name\s*[:=]?\s*(?:"([^"]+)"|'([^']+)'|([^\s,]+))[\s,]+(?:and\s+)?(?:the\s+)?password\s*[:=]?\s*(?:"([^"]+)"|'([^']+)'|([^\s,]+))(?:[\s,]+(?:and\s+)?(?:continue|resume|retry)(?:\s+the\s+test)?)?$/i.exec(prompt);
  if (pair && /^(?:please\s+)?(?:use\s+)?(?:the\s+)?user\s*name\s*[:=]?\s+(?:and|or)\s+password\b/i.test(prompt)) return { prompt: '', invalid: true };
  if (pair) return { prompt: 'Use the provided test login and continue', login: [pair[1] ?? pair[2] ?? pair[3], pair[4] ?? pair[5] ?? pair[6]] };
  if (/\b(?:password|passwd)\b/i.test(prompt) && (/\b(?:user\s*name|login)\b/i.test(prompt) || /\b(?:password|passwd)\s*[:="'\x60]/i.test(prompt))) {
    return { prompt: '', invalid: true };
  }
  return { prompt };
}

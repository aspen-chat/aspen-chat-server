/**
 * How long a message's text is, counted as the deployment's `Limits.messageChars` is: in
 * characters (Unicode scalar values, so an emoji made of one code point is one) of the text as
 * sent, its tags and custom emoji written out as references.
 */
export function messageLength(content: string): number {
  return Array.from(content).length;
}

import type { ReactNode } from "react";

// Keep syntax accents local to a single text page. Render every token
// as a React text node, including any HTML or terminal escape sequences.
export function highlight(value: string, match?: string) {
  const output: ReactNode[] = [];
  let index = 0;
  if (match && value.startsWith(match)) {
    output.push(<mark key="match">{match}</mark>);
    index = match.length;
  }
  const keywords =
    /\b(?:async|await|break|case|class|const|def|elif|else|enum|export|false|fn|for|from|function|if|impl|import|in|interface|let|match|mod|mut|new|null|pub|print|return|static|struct|true|type|undefined|use|var|while)\b/g;
  keywords.lastIndex = index;
  for (const token of value.matchAll(keywords)) {
    if (output.length >= 1024) break;
    output.push(
      value.slice(index, token.index),
      <strong key={token.index}>{token[0]}</strong>,
    );
    index = token.index + token[0].length;
  }
  output.push(value.slice(index));
  return output;
}

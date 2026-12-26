export interface Difference {
  sign: " " | "-" | "+";
  text: string;
}

/** The lines of both texts, with those that are only in one of them marked. */
export function compare(before: string, after: string): Difference[] {
  const a = before.trimEnd().split("\n");
  const b = after.trimEnd().split("\n");
  // The most lines that the rest of both, from each position, have in common.
  const common = Array.from({ length: a.length + 1 }, () =>
    new Array<number>(b.length + 1).fill(0),
  );
  for (let i = a.length - 1; i >= 0; i--)
    for (let j = b.length - 1; j >= 0; j--)
      common[i]![j] =
        a[i] === b[j]
          ? common[i + 1]![j + 1]! + 1
          : Math.max(common[i + 1]![j]!, common[i]![j + 1]!);
  const result: Difference[] = [];
  let [i, j] = [0, 0];
  while (i < a.length || j < b.length) {
    if (i < a.length && j < b.length && a[i] === b[j]) {
      result.push({ sign: " ", text: a[i++]! });
      j++;
    } else if (i < a.length && (j === b.length || common[i + 1]![j]! >= common[i]![j + 1]!)) {
      result.push({ sign: "-", text: a[i++]! });
    } else {
      result.push({ sign: "+", text: b[j++]! });
    }
  }
  return result;
}

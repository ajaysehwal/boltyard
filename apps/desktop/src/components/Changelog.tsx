import { type Block, releases, spans, version } from "../changelog";
import { Dialog } from "../ui";

/** What changed in every version, the latest first. */
export function ChangelogDialog({ onClose }: { onClose: () => void }) {
  return (
    <Dialog title="What's new" size="medium" onClose={onClose}>
      <div className="flex max-h-[min(34rem,70vh)] flex-col gap-8 overflow-y-auto p-5 select-text">
        {releases.map((release) => (
          <article key={release.version} className="flex flex-col gap-2.5">
            <header className="flex items-baseline gap-2.5">
              <h3 className="text-[15px] font-semibold tabular-nums">v{release.version}</h3>
              {release.version === version && <span className="text-accent">Installed</span>}
              <time className="ml-auto text-muted">{release.date}</time>
            </header>
            {release.blocks.map((block, i) => (
              <Content key={i} block={block} />
            ))}
          </article>
        ))}
      </div>
    </Dialog>
  );
}

function Content({ block }: { block: Block }) {
  if (block.type === "heading") return <h4 className="mt-2 font-semibold">{block.text}</h4>;
  if (block.type === "text")
    return (
      <p className="text-muted">
        <Line text={block.text} />
      </p>
    );
  return (
    <ul className="flex list-disc flex-col gap-1.5 pl-4.5 text-muted marker:text-line-strong">
      {block.items.map((item) => (
        <li key={item}>
          <Line text={item} />
        </li>
      ))}
    </ul>
  );
}

const Line = ({ text }: { text: string }) =>
  spans(text).map(({ style, text }, i) =>
    style === "bold" ? (
      <strong key={i} className="font-medium text-text">
        {text}
      </strong>
    ) : style === "code" ? (
      <code key={i} className="font-mono text-[0.92em] text-text">
        {text}
      </code>
    ) : (
      text
    ),
  );

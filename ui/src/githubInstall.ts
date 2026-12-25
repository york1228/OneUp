export type ParsedGitHubLink = {
  repository: string;
  tag: string | null;
  normalizedUrl: string;
};

const PART_RE = /^[A-Za-z0-9._-]+$/;

function validPart(s: string): boolean {
  return (
    s.length > 0 &&
    s.length <= 100 &&
    s !== "." &&
    s !== ".." &&
    PART_RE.test(s)
  );
}

/**
 * Best-effort client-side parser for clipboard detection and instant feedback.
 * Authoritative validation and fetching always happen in the Rust core.
 */
export function parseGitHubLink(input: string): ParsedGitHubLink | null {
  const raw = input.trim();
  if (!raw || /\s/.test(raw)) return null;

  const trimmed = raw.split("#")[0].split("?")[0].replace(/\/+$/, "");
  let path: string;
  if (trimmed.startsWith("https://") || trimmed.startsWith("http://")) {
    const withoutScheme = trimmed.replace(/^https?:\/\//i, "");
    const slash = withoutScheme.indexOf("/");
    if (slash < 0) return null;
    const host = withoutScheme.slice(0, slash);
    if (host.includes("@") || host.includes(":")) return null;
    if (!/^(www\.)?github\.com$/i.test(host)) return null;
    path = withoutScheme.slice(slash + 1);
  } else if (/^(www\.)?github\.com\//i.test(trimmed)) {
    path = trimmed.replace(/^(www\.)?github\.com\//i, "");
  } else {
    if (trimmed.includes("://") || trimmed.includes("@")) return null;
    path = trimmed;
  }

  const segments = path.split("/").filter(Boolean);
  if (segments.length < 2) return null;

  const owner = segments[0];
  const repo = segments[1].replace(/\.git$/i, "");
  if (!validPart(owner) || !validPart(repo)) return null;

  const rest = segments.slice(2);
  let tag: string | null = null;
  if (rest.length === 0) {
    tag = null;
  } else if (
    (rest.length === 1 && rest[0] === "releases") ||
    (rest.length === 2 && rest[0] === "releases" && rest[1] === "latest")
  ) {
    tag = null;
  } else if (rest.length === 3 && rest[0] === "releases" && rest[1] === "tag") {
    if (!validPart(rest[2])) return null;
    tag = rest[2];
  } else {
    return null;
  }

  const repository = `${owner}/${repo}`;
  return {
    repository,
    tag,
    normalizedUrl: tag
      ? `https://github.com/${repository}/releases/tag/${tag}`
      : `https://github.com/${repository}`,
  };
}

export function isChecksumVerified(
  checksum: "OfficialDigest" | "ManifestMatched" | "Missing" | "Ambiguous",
): boolean {
  return checksum === "OfficialDigest" || checksum === "ManifestMatched";
}

export function formatPublishDate(iso: string | null | undefined): string {
  if (!iso) return "";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "";
  return d.toLocaleDateString("zh-CN", {
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
  });
}

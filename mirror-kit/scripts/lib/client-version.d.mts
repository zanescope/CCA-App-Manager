export interface ParsedVersion {
  nums: number[];
  prerelease: string | null;
}
type Raw = string | null | undefined;
export function parseVersion(raw: Raw): ParsedVersion | null;
export function compareVersions(a: Raw, b: Raw): -1 | 0 | 1 | null;
export function compareParsedVersions(a: ParsedVersion, b: ParsedVersion): -1 | 0 | 1;
export function isStableVersion(raw: Raw): boolean;

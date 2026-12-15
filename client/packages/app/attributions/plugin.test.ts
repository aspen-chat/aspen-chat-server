import { describe, expect, it } from "vitest";
import vectors from "../../../../spec/attribution_license_file_vectors.json";
import { licenseNames } from "./plugin";

describe("license files", () => {
  it.each(vectors.files)("reads a file named $name as the vectors say", (file) => {
    expect(licenseNames.isLicenseFile(file.name)).toBe(file.licenseFile);
    expect(licenseNames.isText(file.name)).toBe(file.text);
  });

  it.each(vectors.directories)("reads a directory named $name as the vectors say", (dir) => {
    expect(licenseNames.isUnshipped(dir.name)).toBe(dir.unshipped);
    expect(licenseNames.isLicensesDirectory(dir.name)).toBe(dir.licenses);
  });
});

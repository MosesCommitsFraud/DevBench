import { expect, it } from "vite-plus/test";

import { matchIssueEntries } from "./matchIssueEntries";

const issue = (key: string, title: string) => ({ key, displayKey: `#${key}`, title });
const issues = [
  issue("112", "Sidebar flickers"),
  issue("12", "Login fails on Windows"),
  issue("3", "Windows sidebar is cut off"),
];
const keys = (query: string, limit = 10) =>
  matchIssueEntries(issues, query, limit).map((entry) => entry.key);

it("puts the exact number first and takes it with or without #", () => {
  expect(keys("12")).toEqual(["12", "112"]);
  expect(keys("#12")).toEqual(["12", "112"]);
});

it("needs every word and keeps the given order", () => {
  expect(keys("windows sidebar")).toEqual(["3"]);
  expect(keys("SIDEBAR")).toEqual(["112", "3"]);
  expect(keys("nothing")).toEqual([]);
});

it("lists the first ones for an empty query", () => {
  expect(keys("", 2)).toEqual(["112", "12"]);
});

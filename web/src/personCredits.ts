import { query } from "./api";

export type PersonRole = "actor" | "director";
export type PersonWork = {
  id: string;
  title: string;
  image?: string;
  subtitle?: string;
  date?: string;
  rating?: string;
};
export type PersonListing = {
  items: PersonWork[];
  next?: string;
  total?: number;
};

export function personCreditsPath(person: string, role: PersonRole, page?: string) {
  return query("/api/douban/person", { person, role, page });
}

export function personPagePath(person: string, role: PersonRole) {
  return query("/person", { q: person, role });
}

export function libraryTerm(title: string) {
  return title.replace(/\s+/gu, "");
}

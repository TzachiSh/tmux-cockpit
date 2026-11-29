export interface Page<T> {
  items: T[];
  page: number;
  pageCount: number;
}

export const PAGE_SIZE = 20;

/** Cut `results` into pages of PAGE_SIZE and return page `page`, counted from 1. */
export function paginate<T>(results: T[], page: number): Page<T> {
  const pageCount = Math.max(1, Math.ceil(results.length / PAGE_SIZE));
  const current = Math.min(Math.max(1, page), pageCount);
  const start = (current - 1) * PAGE_SIZE;
  return {
    items: results.slice(start, start + PAGE_SIZE),
    page: current,
    pageCount,
  };
}

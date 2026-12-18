export function filterShortDramaCategories<T extends { type_name: string }>(
  categories: T[],
): T[] {
  return categories.filter(
    ({ type_name }) =>
      type_name.includes('短剧') &&
      !type_name.includes('微短剧')
  );
}

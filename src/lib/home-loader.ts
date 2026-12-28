type HomeSectionHandlers<T> = {
  onData: (data: T) => void;
  onError: (error: unknown) => void;
  onSettled?: () => void;
};

export async function loadHomeSection<T>(
  request: () => Promise<T>,
  handlers: HomeSectionHandlers<T>,
  signal: AbortSignal,
): Promise<void> {
  if (signal.aborted) return;

  try {
    const data = await request();
    if (!signal.aborted) handlers.onData(data);
  } catch (error) {
    if (!signal.aborted) handlers.onError(error);
  } finally {
    if (!signal.aborted) handlers.onSettled?.();
  }
}

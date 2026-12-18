/* eslint-disable no-console */
'use client';

import { invoke } from '@tauri-apps/api/core';
import { useCallback, useEffect, useRef, useState } from 'react';

import { isCurrentSourceRequest } from '@/lib/source-request';
import { ApiSite, RuntimeConfigResponse } from '@/lib/types';

export interface SourceCategory {
  type_id: string | number;
  type_name: string;
  type_pid?: string | number;
}

export interface UseSourceFilterReturn {
  sources: ApiSite[];
  currentSource: string;
  sourceCategories: SourceCategory[];
  isLoadingSources: boolean;
  isLoadingCategories: boolean;
  error: string | null;
  setCurrentSource: (sourceKey: string) => void;
  refreshSources: () => Promise<void>;
}

export function useSourceFilter(): UseSourceFilterReturn {
  const [sources, setSources] = useState<ApiSite[]>([]);
  const [currentSource, setCurrentSourceState] = useState<string>('auto');
  const [sourceCategories, setSourceCategories] = useState<SourceCategory[]>(
    [],
  );
  const [isLoadingSources, setIsLoadingSources] = useState(false);
  const [isLoadingCategories, setIsLoadingCategories] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const categoryRequestIdRef = useRef(0);

  const fetchSources = useCallback(async () => {
    setIsLoadingSources(true);
    setError(null);

    try {
      let useLocalSourceConfig =
        (process.env.NEXT_PUBLIC_STORAGE_TYPE || 'localstorage') ===
        'localstorage';
      try {
        const runtimeConfig = await invoke<RuntimeConfigResponse>(
          'get_runtime_config',
        );
        useLocalSourceConfig = runtimeConfig.use_local_source_config;
      } catch {
        // Fallback to env default when command is unavailable.
      }

      if (useLocalSourceConfig) {
        const config = await invoke<any>('get_config');
        const sourceConfig = config.SourceConfig || [];
        const enabledSources = sourceConfig
          .filter((s: any) => !s.disabled)
          .map((s: any) => ({
            key: s.key,
            api: s.api,
            name: s.name,
            detail: s.detail,
            is_adult: s.is_adult,
          }));
        setSources(enabledSources);
        return;
      }

      const response = await fetch('/api/search/resources', {
        credentials: 'include',
      });
      if (!response.ok) {
        throw new Error('获取数据源列表失败');
      }
      const data: ApiSite[] = await response.json();
      setSources(data);
    } catch (err) {
      console.error('获取数据源失败', err);
      setError(err instanceof Error ? err.message : '未知错误');
    } finally {
      setIsLoadingSources(false);
    }
  }, []);

  const fetchSourceCategories = useCallback(
    async (sourceKey: string) => {
      const requestId = ++categoryRequestIdRef.current;
      setSourceCategories([]);
      if (sourceKey === 'auto') {
        setIsLoadingCategories(false);
        return;
      }

      setIsLoadingCategories(true);
      setError(null);

      try {
        const source = sources.find((s) => s.key === sourceKey);
        if (!source) {
          throw new Error('未找到指定的数据源');
        }

        const categories = await invoke<SourceCategory[]>(
          'get_source_categories',
          { sourceKey },
        );
        if (isCurrentSourceRequest(requestId, categoryRequestIdRef.current)) {
          setSourceCategories(categories);
        }
      } catch (err) {
        if (isCurrentSourceRequest(requestId, categoryRequestIdRef.current)) {
          console.error('获取源分类失败', err);
          setError(err instanceof Error ? err.message : '获取分类失败');
        }
      } finally {
        if (isCurrentSourceRequest(requestId, categoryRequestIdRef.current)) {
          setIsLoadingCategories(false);
        }
      }
    },
    [sources],
  );

  const setCurrentSource = useCallback(
    (sourceKey: string) => {
      setCurrentSourceState(sourceKey);
      fetchSourceCategories(sourceKey);
    },
    [fetchSourceCategories],
  );

  const refreshSources = useCallback(async () => {
    await fetchSources();
  }, [fetchSources]);

  useEffect(() => {
    fetchSources();
  }, [fetchSources]);

  return {
    sources,
    currentSource,
    sourceCategories,
    isLoadingSources,
    isLoadingCategories,
    error,
    setCurrentSource,
    refreshSources,
  };
}

export default useSourceFilter;

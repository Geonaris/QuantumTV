'use client';

/* eslint-disable no-console */

import { invoke } from '@tauri-apps/api/core';
import { useEffect, useMemo, useRef, useState } from 'react';

import { filterShortDramaCategories } from '@/lib/short-drama';
import type { ShortDramaItem } from '@/lib/types';
import { appLayoutClasses, getGridColumnsClass } from '@/lib/ui-layout';
import { type SourceCategory, useSourceFilter } from '@/hooks/useSourceFilter';

import PageLayout from '@/components/PageLayout';
import VideoCard from '@/components/VideoCard';

interface SourceVideoItem {
  vod_id: string | number;
  vod_name: string;
  vod_pic: string;
  vod_remarks?: string;
  vod_year?: string;
}

export default function ShortDramaPage() {
  const {
    sources,
    currentSource,
    sourceCategories,
    isLoadingSources,
    isLoadingCategories,
    error,
    setCurrentSource,
  } = useSourceFilter();
  const [selectedCategory, setSelectedCategory] = useState<SourceCategory | null>(null);
  const [items, setItems] = useState<SourceVideoItem[]>([]);
  const [hotItems, setHotItems] = useState<ShortDramaItem[]>([]);
  const [isLoadingItems, setIsLoadingItems] = useState(false);
  const requestIdRef = useRef(0);
  const source = sources.find((item) => item.key === currentSource);
  const shortDramaCategories = useMemo(
    () => filterShortDramaCategories(sourceCategories),
    [sourceCategories],
  );

  useEffect(() => {
    setSelectedCategory(null);
    setItems([]);
    setHotItems([]);
    setIsLoadingItems(false);
    requestIdRef.current += 1;
  }, [currentSource]);

  useEffect(() => {
    if (isLoadingCategories || shortDramaCategories.length === 0) return;
    setSelectedCategory((selected) =>
      shortDramaCategories.some((category) => category.type_id === selected?.type_id)
        ? selected
        : shortDramaCategories[0],
    );
  }, [isLoadingCategories, shortDramaCategories]);

  useEffect(() => {
    if (currentSource !== 'auto') return;
    const requestId = ++requestIdRef.current;
    setIsLoadingItems(true);

    void invoke<ShortDramaItem[]>('get_short_drama_recommendations', { limit: 20 })
      .then((data) => {
        if (requestId === requestIdRef.current) setHotItems(data);
      })
      .catch((error) => {
        console.error('获取热门短剧失败:', error);
        if (requestId === requestIdRef.current) setHotItems([]);
      })
      .finally(() => {
        if (requestId === requestIdRef.current) setIsLoadingItems(false);
      });

    return () => {
      requestIdRef.current += 1;
    };
  }, [currentSource]);

  useEffect(() => {
    if (!selectedCategory || currentSource === 'auto') return;
    const requestId = ++requestIdRef.current;
    setItems([]);
    setIsLoadingItems(true);

    void invoke<SourceVideoItem[]>('get_source_videos_by_type', {
      sourceKey: currentSource,
      typeId: String(selectedCategory.type_id),
      page: 1,
    })
      .then((data) => {
        if (requestId === requestIdRef.current) setItems(data);
      })
      .catch((error) => {
        console.error('获取短剧数据失败:', error);
        if (requestId === requestIdRef.current) setItems([]);
      })
      .finally(() => {
        if (requestId === requestIdRef.current) setIsLoadingItems(false);
      });

    return () => {
      requestIdRef.current += 1;
    };
  }, [currentSource, selectedCategory]);

  const handleSourceChange = (sourceKey: string) => {
    setSelectedCategory(null);
    setItems([]);
    setCurrentSource(sourceKey);
  };

  return (
    <PageLayout activePath='/short-drama'>
      <div
        className={`${appLayoutClasses.pageShell} overflow-visible py-4 max-[375px]:py-3.5 min-[834px]:py-7 min-[1440px]:py-9`}
      >
        <header className='mb-6 space-y-4 max-[375px]:mb-5 min-[834px]:mb-9 min-[834px]:space-y-6'>
          <div>
            <h1 className='mb-1 text-xl font-bold text-gray-800 max-[375px]:text-lg min-[834px]:mb-2 min-[834px]:text-[2rem] min-[1440px]:text-[2.25rem] dark:text-gray-200'>
              短剧
            </h1>
            <p className='text-sm text-gray-600 max-[375px]:text-[0.82rem] min-[834px]:text-base min-[1440px]:text-[1.05rem] dark:text-gray-400'>
              从已配置的视频源中发现短剧
            </p>
          </div>
        </header>

        <div className='rounded-2xl border border-gray-200/30 bg-white/60 p-4 max-[375px]:p-3 min-[834px]:p-6 min-[1440px]:p-7 dark:border-gray-700/30 dark:bg-gray-800/40'>
          <div className='mb-5 flex flex-col gap-4'>
            <div className='mb-1 flex flex-col gap-2'>
              <span className='text-xs font-medium text-gray-600 dark:text-gray-400 sm:text-sm'>
                数据源
              </span>
              {isLoadingSources ? (
                <p className='px-3 py-2 text-sm text-gray-500'>加载中...</p>
              ) : (
                <div
                  className='flex gap-1.5 overflow-x-auto py-1 sm:gap-2'
                  role='group'
                  aria-label='数据源'
                  style={{ scrollbarWidth: 'none', msOverflowStyle: 'none' }}
                >
                  <button
                    type='button'
                    onClick={() => handleSourceChange('auto')}
                    aria-pressed={currentSource === 'auto'}
                    className={`shrink-0 whitespace-nowrap rounded-lg px-2 py-1 text-xs font-medium transition-all duration-200 sm:px-3 sm:py-1.5 sm:text-sm ${
                      currentSource === 'auto'
                        ? 'scale-105 bg-blue-500 text-white shadow-md shadow-blue-500/30'
                        : 'bg-gray-100 text-gray-700 hover:scale-102 hover:bg-gray-200 dark:bg-gray-700 dark:text-gray-300 dark:hover:bg-gray-600'
                    }`}
                  >
                    热门推荐
                  </button>
                  {sources.map((item) => (
                    <button
                      key={item.key}
                      type='button'
                      onClick={() => handleSourceChange(item.key)}
                      aria-pressed={currentSource === item.key}
                      className={`shrink-0 whitespace-nowrap rounded-lg px-2 py-1 text-xs font-medium transition-all duration-200 sm:px-3 sm:py-1.5 sm:text-sm ${
                        currentSource === item.key
                          ? 'scale-105 bg-blue-500 text-white shadow-md shadow-blue-500/30'
                          : 'bg-gray-100 text-gray-700 hover:scale-102 hover:bg-gray-200 dark:bg-gray-700 dark:text-gray-300 dark:hover:bg-gray-600'
                      }`}
                    >
                      {item.name}
                    </button>
                  ))}
                </div>
              )}
            </div>

          </div>

        </div>

        <div
          className={`${appLayoutClasses.pageContent} mt-8 overflow-visible max-[375px]:mt-6 min-[834px]:mt-9 min-[1440px]:mt-10`}
        >
          <div
            className={`${getGridColumnsClass('dense')} grid-cols-3 max-[375px]:grid-cols-3 gap-y-6 max-[375px]:gap-y-5`}
          >
            {isLoadingItems || (currentSource !== 'auto' && isLoadingCategories) ? (
              <p className='col-span-full py-10 text-center text-gray-500'>加载短剧...</p>
            ) : currentSource === 'auto' ? (
              hotItems.length > 0 ? (
                hotItems.map((item) => (
                  <VideoCard
                    key={item.id}
                    title={item.title}
                    poster={item.cover}
                    from='recommendation'
                  />
                ))
              ) : (
                <p className='col-span-full py-10 text-center text-gray-500 dark:text-gray-400'>
                  暂无热门短剧
                </p>
              )
            ) : items.length > 0 ? (
              items.map((item, index) => (
                <VideoCard
                  key={`${currentSource}-${item.vod_id}-${index}`}
                  id={String(item.vod_id)}
                  source={currentSource}
                  source_name={source?.name}
                  title={item.vod_name}
                  poster={item.vod_pic}
                  year={item.vod_year}
                  from='search'
                />
              ))
            ) : currentSource !== 'auto' && error ? (
              <p className='col-span-full py-10 text-center text-gray-500 dark:text-gray-400'>
                加载失败：{error}
              </p>
            ) : currentSource !== 'auto' && shortDramaCategories.length === 0 ? (
              <p className='col-span-full py-10 text-center text-gray-500 dark:text-gray-400'>
                该数据源没有短剧
              </p>
            ) : selectedCategory ? (
              <p className='col-span-full py-10 text-center text-gray-500 dark:text-gray-400'>
                该数据源暂无短剧
              </p>
            ) : null}
          </div>
        </div>
      </div>
    </PageLayout>
  );
}

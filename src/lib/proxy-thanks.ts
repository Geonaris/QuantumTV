type ProxyThanksInfo = { text: string; url: string };

export function getProxyThanksInfo(proxyType: string): ProxyThanksInfo | null {
  switch (proxyType) {
    case 'cors-proxy-zwei':
      return {
        text: 'Thanks to @Zwei',
        url: 'https://github.com/bestzwei',
      };
    case 'cmliussss-cdn-tencent':
    case 'cmliussss-cdn-ali':
      return {
        text: 'Thanks to @CMLiussss',
        url: 'https://github.com/cmliu',
      };
    default:
      return null;
  }
}

import vue from '@vitejs/plugin-vue'
import { defineConfig } from 'vite'

// https://vite.dev/config/
export default defineConfig({
  plugins: [vue()],
  server: {
    // 监听所有网卡：同一局域网的手机/其它电脑要能用 http://<电脑IP>:8788 打开网页。
    // 只本机用时可改回 '127.0.0.1'。
    host: '0.0.0.0',
    port: 8788,
    proxy: {
      '/api': {
        target: 'http://127.0.0.1:8787',
        changeOrigin: true,
      },
    },
  },
})

import { fileURLToPath } from 'node:url'
import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'

const root = (path: string) => fileURLToPath(new URL(path, import.meta.url))
const repo = process.env.SOURCE_REPOSITORY || 'the-omega-institute/lean4human'
const sourceUrl = 'https://github.com/' + repo

export default defineConfig({
  define: { 'import.meta.env.VITE_SOURCE_URL': JSON.stringify(sourceUrl) },
  plugins: [react()],
  build: {
    rolldownOptions: {
      output: {
        codeSplitting: {
          groups: [
            { name: 'vendor-react', test: /node_modules[\\/](react|react-dom|scheduler)[\\/]/ },
            { name: 'assistant-zod', test: /node_modules[\\/]zod[\\/]/ },
          ],
        },
      },
    },
  },
  server: {
    fs: { allow: [root('./'), root('../locales.json')] },
    proxy: {
      '/api': { target: `http://127.0.0.1:${process.env.PORT ?? '3001'}`, ws: true },
      '/og': { target: `http://127.0.0.1:${process.env.PORT ?? '3001'}`, rewrite: path => '/api/v1' + path },
    },
  },
})

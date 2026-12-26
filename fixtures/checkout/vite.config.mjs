import { fileURLToPath } from 'node:url';

const relative = (path) => fileURLToPath(new URL(path, import.meta.url));

export default {
  root: relative('./'),
  resolve: {
    alias: {
      react: relative('../../studio/node_modules/react'),
      'react-dom': relative('../../studio/node_modules/react-dom'),
    },
  },
  esbuild: { jsx: 'automatic' },
  define: { 'process.env.NODE_ENV': '"production"' },
  build: {
    lib: {
      entry: relative('./main.tsx'),
      name: 'CheckoutWorkshop',
      formats: ['iife'],
      fileName: () => 'checkout.js',
    },
  },
};

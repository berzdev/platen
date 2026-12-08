import { mount } from 'svelte';
import './app.css';
import App from './App.svelte';
import { i18n } from './lib/i18n.svelte';
import { applyTheme } from './lib/store.svelte';

document.documentElement.lang = i18n.lang;
applyTheme();
matchMedia('(prefers-color-scheme: light)').addEventListener('change', applyTheme);
mount(App, { target: document.getElementById('app')! });

import { mount } from 'svelte';
import App from './App.svelte';
import './styles/kindred.css';

const target = document.getElementById('app');
mount(App, { target });

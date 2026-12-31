import { createApp } from 'vue'
import './style.css'
import App from './App.vue'
import { startModelCatalog } from './modelCatalog'

startModelCatalog()
createApp(App).mount('#app')

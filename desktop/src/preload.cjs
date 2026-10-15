// Gives the App settings window (and only it) access to config.env through the main process.
const { contextBridge, ipcRenderer } = require("electron");

contextBridge.exposeInMainWorld("planner", {
  load: () => ipcRenderer.invoke("settings:load"),
  save: (values) => ipcRenderer.invoke("settings:save", values),
  browse: () => ipcRenderer.invoke("settings:browse"),
  browseClaude: () => ipcRenderer.invoke("settings:browse-claude"),
  openFile: () => ipcRenderer.invoke("settings:open-file"),
});

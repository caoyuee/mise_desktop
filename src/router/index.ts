import { createRouter, createWebHistory } from "vue-router";

export const routes = [
  {
    path: "/",
    name: "dashboard",
    label: "总览",
    description: "环境总览",
    component: () => import("../views/DashboardView.vue"),
  },
  {
    path: "/tools",
    name: "tools",
    label: "工具",
    description: "工具版本",
    component: () => import("../views/ToolsView.vue"),
  },
  {
    path: "/projects",
    name: "projects",
    label: "项目",
    description: "项目覆盖",
    component: () => import("../views/ProjectsView.vue"),
  },
  {
    path: "/config",
    name: "config",
    label: "配置",
    description: "全局配置",
    component: () => import("../views/ConfigView.vue"),
  },
] as const;

export const router = createRouter({
  history: createWebHistory(),
  routes,
});

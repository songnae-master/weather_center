import { defineRailway, github, project, service } from "railway/iac";
// This repository manages only its own resources in the environment. Other
// repositories export their own partial name.
// See https://docs.railway.com/infrastructure-as-code#multi-repo-projects
export const partial = "weather_center";
export default defineRailway(() => {
  const weather_center = service("weather_center", {
    source: github("songnae-master/weather_center", { branch: "main", checkSuites: false }),
    build: { buildEnvironment: "V3", builder: "DOCKERFILE", dockerfilePath: "Dockerfile" },
    healthcheck: "/api/status",
    replicas: { "asia-southeast1-eqsg3a": 1 },
    networking: { privateNetworkEndpoint: "weathercenter" },
  });

  return project("weather-center", {
    variables: { managed: false },
    resources: [weather_center],
  });
});

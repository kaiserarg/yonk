import { Controller, Get, HttpCode, Injectable, UseGuards } from "./http";
import { AuthGuard } from "./auth";

@Controller("users")
export class UsersController {
  @Get("/users")
  @HttpCode(200)
  list(): string[] {
    const names = ["a", "b"];
    names.sort();
    return names.slice();
  }

  ping(): string {
    return "pong";
  }
}

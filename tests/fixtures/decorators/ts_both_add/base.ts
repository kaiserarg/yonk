import { Controller, Get, HttpCode, Injectable, UseGuards } from "./http";
import { AuthGuard } from "./auth";

export class UsersController {
  @Get("/users")
  list(): string[] {
    const names = ["a", "b"];
    names.sort();
    return names;
  }

  ping(): string {
    return "pong";
  }
}

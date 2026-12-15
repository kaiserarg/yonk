import { Controller, Get, HttpCode, Injectable, UseGuards } from "./http";
import { AuthGuard } from "./auth";

@Injectable()
export class UsersController {
  @Get("/users")
  @UseGuards(AuthGuard)
  list(): string[] {
    const names = ["a", "b"];
    names.sort();
    return names;
  }

  ping(): string {
    return "pong";
  }
}

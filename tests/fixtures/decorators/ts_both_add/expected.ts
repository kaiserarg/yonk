import { Controller, Get, HttpCode, Injectable, UseGuards } from "./http";
import { AuthGuard } from "./auth";

@Injectable()
@Controller("users")
export class UsersController {
  @Get("/users")
  @UseGuards(AuthGuard)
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

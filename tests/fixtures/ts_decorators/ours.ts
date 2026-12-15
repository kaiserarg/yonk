class Api {
  @get("/a")
  a(): string {
    return "a";
  }

  @get("/b")
  b(): string {
    return "b";
  }
}

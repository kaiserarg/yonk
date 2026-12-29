Chart.prototype.destroy = function(easingDecimal) {
  this.clear();
  Chart.pluginService.notifyPlugins('destroy', [this, easingDecimal]);
  delete Chart.instances[this.id];
};
